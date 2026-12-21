//! `clancy autoconfig`: from a benchmark's result and the options' costs
//! (`clancy_game::cost`), the settings that reach a frame rate, proposed and
//! not written.
//!
//! The model: the card's time a frame (the result's `card_ms_avg`, else its
//! frame time) is a reference frame times one factor per option, each
//! factor `1 + share` where `share` is the part of the frame the option's
//! value adds over the reference value as the cost table measured it (rows
//! `run_delta` and `run_gpu`: our test settings, 1440p, native render). A
//! change of value scales the card's time by the ratio of the factors. The
//! processor's time is not modelled: where the run shows the card waiting
//! (its time well under the frame's), the frame time stands as a floor no
//! setting of the card lowers.
//!
//! Greedy, one step of one option at a time: while the predicted frame rate
//! is under the goal (the target and 5%), the step down that saves the most
//! card time for each point of picture it loses; then, while it stays over,
//! the step up that costs the least card time for each point it gains (the
//! title's own options never over the value the run had: only the upscaler's
//! mode goes higher).
//! Steps with measured costs first; a step with an estimated cost (an
//! option's level in the table, no number) only when those are spent, and
//! never with `--measured-only`. Each change says which it rests on.
//!
//! The upscaler follows the card's maker: DLSS on NVIDIA (never on a GTX),
//! FSR on AMD and Intel; never FSR on an NVIDIA card nor DLSS on another.
//! Frame generation is never a way to the target: the frame rates are the
//! title's own frames, and frame generation on in the run is proposed off,
//! its card time not counted as a gain.

use clancy_game::cost::{self, Level, Source};

use super::result::BenchResult;

/// The frame rate aimed at when none is asked for.
pub(crate) const DEFAULT_TARGET_FPS: u32 = 30;

/// What the player puts first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Prefer {
    /// The render size last: the upscaler's mode weighs more than the
    /// title's options, and its ultra performance mode is never proposed.
    Quality,
    /// The render size first: the upscaler's mode weighs less.
    Balanced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

/// The card's maker by its PCI vendor id (`0x10de`, as `clancy adapter` writes it).
pub(crate) fn vendor_of(id: &str) -> Vendor {
    let id = id.trim().trim_start_matches("0x").trim_start_matches("0X");
    match u32::from_str_radix(id, 16) {
        Ok(0x10de) => Vendor::Nvidia,
        Ok(0x1002 | 0x1022) => Vendor::Amd,
        Ok(0x8086) => Vendor::Intel,
        _ => Vendor::Other,
    }
}

/// What a change or a figure rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Basis {
    /// A rule, not a cost (the upscaler by the card's maker, the cap, no
    /// frame generation).
    Rule,
    /// Costs the table has numbers for.
    Measured,
    /// A level of the table, or a value between two measured ones.
    Estimated,
}

impl Basis {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Basis::Rule => "rule",
            Basis::Measured => "measured",
            Basis::Estimated => "estimated",
        }
    }
}

/// The steps the frame-rate cap takes (the settings' `frame_rate` choices).
const CAPS: [u32; 5] = [30, 40, 60, 120, 240];

/// The goal over the target: the noise of one run and some.
const MARGIN: f64 = 1.05;

/// The cost table's amounts whose second number is the share of the frame, in %.
const FRAME_SHARES: [&str; 2] = ["run_delta", "run_gpu"];

/// An option whose values the cost table measured, cheapest first, with the
/// points of picture each value is worth (judgement) and the value the
/// measures are against.
struct Ladder {
    key: &'static str,
    reference: &'static str,
    rungs: &'static [(&'static str, f64)],
}

const UPSCALER_MODE: &str = "upscaler_mode";

const LADDERS: &[Ladder] = &[
    Ladder {
        key: UPSCALER_MODE,
        reference: "native",
        rungs: &[
            ("ultra performance", 3.0),
            ("performance", 6.0),
            ("balanced", 7.0),
            ("quality", 8.0),
            ("ultra quality", 9.0),
            ("native", 10.0),
        ],
    },
    Ladder { key: "global_illumination_quality", reference: "default", rungs: &[("default", 0.0), ("ultra", 3.0)] },
    Ladder { key: "rt_local_shadows", reference: "default", rungs: &[("default", 0.0), ("ultra", 2.0)] },
    Ladder { key: "local_shadow_quality", reference: "default", rungs: &[("default", 0.0), ("ultra", 1.0)] },
    Ladder { key: "directional_shadow_quality", reference: "default", rungs: &[("default", 0.0), ("ultra", 1.0)] },
    Ladder { key: "rt_directional_shadows", reference: "default", rungs: &[("default", 0.0), ("ultra", 1.0)] },
];

/// Options never changed for the frame rate: the output size (the screen's),
/// what is not the picture's cost, and what has a rule of its own (the cap,
/// frame generation).
const LEFT_ALONE: &[&str] = &[
    "resolution",
    "frame_rate",
    "desired_fps",
    "graphics_quality_preset",
    "sync_interval",
    "gamma",
    "frame_generation",
    "frame_generator",
];

/// A value's factor on the card's time over its ladder's reference, by the
/// cost table: measured where a row has the share, else estimated for the
/// upscaler's ultra quality (between quality and native by the pixels drawn).
fn factor(key: &str, reference: &str, value: &str) -> Option<(f64, Basis)> {
    if value == reference {
        return Some((1.0, Basis::Measured));
    }
    let measured = cost::COSTS.iter().find(|c| {
        c.key == key && c.value == value && c.source == Source::Measured && c.amount.is_some_and(|a| FRAME_SHARES.contains(&a.id))
    });
    if let Some(share) = measured.and_then(|c| c.amount).and_then(|a| a.numbers.get(1)) {
        return Some((1.0 + share / 100.0, Basis::Measured));
    }
    if key == UPSCALER_MODE && value == "ultra quality" {
        let (quality, _) = factor(key, reference, "quality")?;
        // Pixels drawn: native 1, ultra quality 0.77², quality (2/3)².
        let between = (1.0 - 0.77f64.powi(2)) / (1.0 - (2.0f64 / 3.0).powi(2));
        return Some((1.0 - (1.0 - quality) * between, Basis::Estimated));
    }
    None
}

/// The part of the frame an option's estimated level stands for, going from
/// its dearest value to its default: half the middle of the level's band
/// (low under ~3%, medium ~3-10%, high over ~10%).
fn estimated_share(level: Level) -> Option<f64> {
    match level {
        Level::None => None,
        Level::Low => Some(0.0075),
        Level::Medium => Some(0.0325),
        Level::High => Some(0.06),
    }
}

/// One option the proposal may move: its values cheapest first, each with
/// its points, factor and basis; where it stands and where it started.
#[derive(Clone, Debug)]
struct Track {
    key: String,
    rungs: Vec<(String, f64, f64, Basis)>,
    at: usize,
    start: usize,
    /// The upscaler's mode while the title's own upscaler draws (at two
    /// thirds of the output, quality's size): a move turns the card's
    /// upscaler on.
    title_own: bool,
}

/// What the player asked for.
#[derive(Clone, Debug)]
pub(crate) struct Ask {
    pub target_fps: f64,
    pub prefer: Prefer,
    pub measured_only: bool,
    /// The upscalers that run on this PC (`dlss`, `fsr`, `dittosr`), as the
    /// launcher knows them; none given: the card maker's own.
    pub upscalers: Option<Vec<String>>,
}

/// One change of the proposal.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    pub key: String,
    pub from: String,
    pub to: String,
    pub basis: Basis,
    /// `vendor` (the upscaler by the card's maker), `cap`, `fg` (frame
    /// generation off), `gpu` (to reach the target), `headroom` (the
    /// picture back where there is room), `vram` (the card's memory full in
    /// the run).
    pub reason: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Proposal {
    pub target_fps: f64,
    pub measured_fps: f64,
    pub predicted_fps: f64,
    pub reachable: bool,
    /// The worst basis of the figures the prediction used.
    pub basis: Basis,
    /// What holds the predicted frame rate: `gpu`, `cpu`, `cap`.
    pub limit: &'static str,
    pub changes: Vec<Change>,
    pub notes: Vec<String>,
}

fn weight(key: &str, prefer: Prefer) -> f64 {
    match (key == UPSCALER_MODE, prefer) {
        (true, Prefer::Quality) => 1.5,
        (true, Prefer::Balanced) => 0.6,
        (false, _) => 1.0,
    }
}

/// The proposal for result `r`.
pub(crate) fn propose(r: &BenchResult, ask: &Ask) -> Result<Proposal, String> {
    if r.get("status") != Some("ok") {
        return Err(format!("the run did not finish (status {})", r.get("status").unwrap_or("-")));
    }
    let fps = r.number("fps_avg").filter(|f| *f > 0.0).ok_or("the result has no fps_avg")?;
    if !(1.0..=1000.0).contains(&ask.target_fps) {
        return Err("the target is not a frame rate".to_owned());
    }
    let frame_ms = r.number("frame_ms_avg").filter(|m| *m > 0.0).unwrap_or(1000.0 / fps);
    let config: std::collections::HashMap<&str, &str> = r.config().collect();
    let value = |key: &str| config.get(key).copied().unwrap_or("default");
    let vendor = vendor_of(r.get("vendor").unwrap_or(""));
    let gtx = vendor == Vendor::Nvidia && r.get("card").is_some_and(|c| c.to_ascii_uppercase().contains("GTX"));
    let mut notes = Vec::new();
    let mut changes = Vec::new();

    // Frame generation: never a way to the target; on in the run, proposed off.
    let fg = value("frame_generation");
    if !matches!(fg, "default" | "off") {
        changes.push(Change { key: "frame_generation".into(), from: fg.into(), to: "off".into(), basis: Basis::Rule, reason: "fg" });
        notes.push(
            "frame generation was on: proposed off, and the card time it frees is not counted (the frame rates are the title's own frames)"
                .to_owned(),
        );
    }

    // The upscaler by the card's maker.
    let runs = |name: &str| match &ask.upscalers {
        Some(list) => list.iter().any(|u| u.trim().eq_ignore_ascii_case(name)),
        None => match vendor {
            Vendor::Nvidia => name == "dlss" && !gtx,
            _ => name == "fsr",
        },
    };
    let own = match vendor {
        Vendor::Nvidia => (!gtx && runs("dlss")).then_some("dlss"),
        _ => runs("fsr").then_some("fsr"),
    };
    if gtx {
        notes.push("GTX cards have no DLSS and the layer does not support them; FSR is never proposed on NVIDIA".to_owned());
    }
    let asked = value("upscaler");
    // The layer's default: DLSS where the card has it, else FSR (where its files are: on an
    // NVIDIA card without DLSS taken as FSR, so the rule below writes the upscaler off).
    let effective = match asked {
        "default" => match vendor {
            Vendor::Nvidia if !gtx && runs("dlss") => "dlss",
            Vendor::Nvidia => "fsr",
            _ if runs("fsr") => "fsr",
            _ => "off",
        },
        other => other,
    };
    let mut upscaler = effective;
    if matches!(effective, "dlss" | "fsr") && Some(effective) != own {
        upscaler = own.unwrap_or("off");
        changes.push(Change { key: "upscaler".into(), from: asked.into(), to: upscaler.into(), basis: Basis::Rule, reason: "vendor" });
        notes.push(format!("{effective} is not this card's upscaler: the same cost is assumed for {upscaler}"));
    }

    // The options the proposal moves.
    let mut tracks: Vec<Track> = Vec::new();
    let mut fixed: Vec<String> = Vec::new();
    for ladder in LADDERS {
        let rungs: Option<Vec<(String, f64, f64, Basis)>> = ladder
            .rungs
            .iter()
            // (Kept where the run had it: there it is where the way up starts.)
            .filter(|(v, _)| {
                ladder.key != UPSCALER_MODE || ask.prefer != Prefer::Quality || *v != "ultra performance" || value(UPSCALER_MODE) == *v
            })
            .map(|&(v, points)| factor(ladder.key, ladder.reference, v).map(|(f, b)| (v.to_owned(), points, f, b)))
            .collect();
        let Some(rungs) = rungs else {
            continue;
        };
        let mut title_own = false;
        let now = if ladder.key == UPSCALER_MODE {
            match upscaler {
                "dlss" | "fsr" | "dittosr" => Some(match value(UPSCALER_MODE) {
                    "default" => "performance",
                    v => v,
                }),
                // The title's own renders at two thirds: quality's size.
                _ if own.is_some() => {
                    title_own = true;
                    Some("quality")
                }
                _ => None,
            }
        } else {
            Some(value(ladder.key))
        };
        let Some(now) = now else {
            continue;
        };
        match rungs.iter().position(|(v, ..)| v == now) {
            Some(at) => tracks.push(Track { key: ladder.key.into(), rungs, at, start: at, title_own }),
            None => fixed.push(format!("{}={now}", ladder.key)),
        }
    }
    // The title's own options at their dearest value with an estimated cost.
    for s in clancy_game::settings::SETTINGS {
        let now = value(s.key);
        if !s.target.in_block() || LEFT_ALONE.contains(&s.key) || LADDERS.iter().any(|l| l.key == s.key) || !matches!(now, "ultra" | "on") {
            continue;
        }
        let Some(row) = cost::of(s.key, Some(now)).filter(|c| c.source == Source::Estimated) else {
            continue;
        };
        if let Some(share) = estimated_share(row.levels[0]) {
            let rungs = vec![("default".to_owned(), 0.0, 1.0 / (1.0 + share), Basis::Estimated), (now.to_owned(), 1.0, 1.0, Basis::Estimated)];
            tracks.push(Track { key: s.key.into(), rungs, at: 1, start: 1, title_own: false });
        }
    }
    if !fixed.is_empty() {
        notes.push(format!("no measured cost for {}: left as they are", fixed.join(", ")));
    }

    // The card's time now, and the floor the processor sets.
    let card_ms = r.number("card_ms_avg").filter(|m| *m > 0.0);
    if card_ms.is_none() {
        notes.push("the card's time was not measured: the frame time stands for it".to_owned());
    }
    let gpu_now = card_ms.unwrap_or(frame_ms);
    let cap_now = value("frame_rate").parse::<f64>().ok().filter(|c| *c > 0.0);
    // At the title's own cap (`default`, not known here) a run stands at one of the steps.
    let capped = match cap_now {
        Some(c) => fps >= 0.97 * c,
        None => CAPS.iter().any(|&c| (fps / f64::from(c) - 1.0).abs() < 0.03),
    };
    let cpu_floor = match card_ms {
        Some(card) if !capped && card < 0.85 * frame_ms => {
            notes.push(format!("the card waited in the run ({card:.1} of {frame_ms:.1} ms a frame): the processor or the game holds the frame rate"));
            Some(frame_ms)
        }
        _ => None,
    };
    if cpu_floor.is_none() {
        notes.push("the prediction takes the processor to keep up".to_owned());
    }
    let product = |tracks: &[Track]| tracks.iter().map(|t| t.rungs[t.at].2).product::<f64>();
    let reference = gpu_now / product(&tracks);
    let uncapped = |tracks: &[Track]| 1000.0 / (reference * product(tracks)).max(cpu_floor.unwrap_or(0.0));

    // The cap: at or over the target.
    let target = ask.target_fps;
    let cap = match cap_now {
        Some(c) if c >= target => c,
        _ => {
            let step = CAPS.iter().copied().find(|&c| f64::from(c) >= target).unwrap_or(240);
            changes.push(Change {
                key: "frame_rate".into(),
                from: value("frame_rate").into(),
                to: step.to_string(),
                basis: Basis::Rule,
                reason: "cap",
            });
            f64::from(step)
        }
    };
    let goal = target * MARGIN;

    // Down while under the goal: the most card time saved for each point lost.
    let allowed = |b: Basis, estimates: bool| b != Basis::Estimated || estimates;
    for estimates in [false, !ask.measured_only] {
        while uncapped(&tracks) < goal {
            if cpu_floor.is_some_and(|floor| reference * product(&tracks) <= floor) {
                break;
            }
            let now = reference * product(&tracks);
            // The next value down whose step rests on what this pass allows (a value of an
            // estimated cost is passed over while only measured ones are).
            let best = (0..tracks.len())
                .filter_map(|i| {
                    let t = &tracks[i];
                    let from = &t.rungs[t.at];
                    let j = (0..t.at).rev().find(|&j| allowed(from.3.max(t.rungs[j].3), estimates))?;
                    let to = &t.rungs[j];
                    let saved = now - now / from.2 * to.2;
                    let lost = (from.1 - to.1) * weight(&t.key, ask.prefer);
                    (saved > 0.0).then_some((i, j, saved / lost.max(0.01)))
                })
                .max_by(|a, b| a.2.total_cmp(&b.2));
            match best {
                Some((i, j, _)) => tracks[i].at = j,
                None => break,
            }
        }
    }
    // Up while it stays over: the least card time for each point gained.
    loop {
        let now = reference * product(&tracks);
        let best = (0..tracks.len())
            .filter_map(|i| {
                let t = &tracks[i];
                let from = &t.rungs[t.at];
                let j = (t.at + 1..t.rungs.len()).find(|&j| allowed(from.3.max(t.rungs[j].3), !ask.measured_only))?;
                if t.key != UPSCALER_MODE && j > t.start {
                    return None;
                }
                let to = &t.rungs[j];
                let mut moved = tracks.clone();
                moved[i].at = j;
                (uncapped(&moved) >= goal).then(|| {
                    let added = now / from.2 * to.2 - now;
                    (i, j, added.max(0.0) / ((to.1 - from.1) * weight(&t.key, ask.prefer)).max(0.01))
                })
            })
            .min_by(|a, b| a.2.total_cmp(&b.2));
        match best {
            Some((i, j, _)) => tracks[i].at = j,
            None => break,
        }
    }

    // The changes, and what the prediction rests on.
    let mut basis = Basis::Measured;
    for t in &tracks {
        if t.at == t.start {
            continue;
        }
        let step = t.rungs[t.at].3.max(t.rungs[t.start].3);
        basis = basis.max(step);
        let reason = if t.at < t.start { "gpu" } else { "headroom" };
        if t.title_own {
            let to = own.unwrap_or("off");
            changes.push(Change { key: "upscaler".into(), from: asked.into(), to: to.into(), basis: Basis::Rule, reason: "vendor" });
            notes.push("the title's own upscaler draws at quality's size: the same cost is assumed there".to_owned());
            basis = basis.max(Basis::Estimated);
        }
        changes.push(Change { key: t.key.clone(), from: value(&t.key).to_owned(), to: t.rungs[t.at].0.clone(), basis: step, reason });
    }
    // The card's memory full in the run: textures a level down (no frame rate in it).
    let used = r.number("vram_used_max_mb").unwrap_or(0.0);
    let budget = r.number("vram_budget_mb").unwrap_or(0.0);
    if budget > 0.0 && used >= 0.95 * budget && matches!(value("texture_detail"), "default" | "full") {
        changes.push(Change {
            key: "texture_detail".into(),
            from: value("texture_detail").into(),
            to: "1 level down".into(),
            basis: Basis::Estimated,
            reason: "vram",
        });
    }
    let free = uncapped(&tracks);
    let predicted = free.min(cap);
    let limit = if free > cap {
        "cap"
    } else if cpu_floor.is_some_and(|floor| reference * product(&tracks) <= floor) {
        "cpu"
    } else {
        "gpu"
    };
    Ok(Proposal {
        target_fps: target,
        measured_fps: fps,
        predicted_fps: predicted,
        reachable: predicted >= target * 0.995,
        basis,
        limit,
        changes,
        notes,
    })
}

/// The command's output: `key<TAB>value` lines, a `set` line a change
/// (`set<TAB>key<TAB>value<TAB>was<TAB>basis<TAB>reason`) and a `note` line each.
pub(crate) fn text(p: &Proposal) -> String {
    let mut out = String::from("autoconfig\t1\n");
    out.push_str(&format!("target_fps\t{}\n", p.target_fps));
    out.push_str(&format!("measured_fps\t{:.1}\n", p.measured_fps));
    out.push_str(&format!("predicted_fps\t{:.1}\n", p.predicted_fps));
    out.push_str(&format!("reachable\t{}\n", if p.reachable { "yes" } else { "no" }));
    out.push_str(&format!("basis\t{}\n", p.basis.as_str()));
    out.push_str(&format!("limit\t{}\n", p.limit));
    for c in &p.changes {
        out.push_str(&format!("set\t{}\t{}\t{}\t{}\t{}\n", c.key, c.to, c.from, c.basis.as_str(), c.reason));
    }
    for n in &p.notes {
        out.push_str(&format!("note\t{}\n", n.replace(['\t', '\n'], " ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A result as a run on `card` (`vendor`) leaves it: `fps` and the card's
    /// time `card_ms`, at the settings `config`.
    fn result(card: &str, vendor: &str, fps: f64, card_ms: Option<f64>, config: &[(&str, &str)]) -> BenchResult {
        let mut r = BenchResult::new();
        r.set("status", "ok");
        r.set("card", card);
        r.set("vendor", vendor);
        r.set("fps_avg", fps);
        r.set("frame_ms_avg", 1000.0 / fps);
        if let Some(ms) = card_ms {
            r.set("card_ms_avg", ms);
        }
        for (k, v) in config {
            r.set(&format!("config.{k}"), v);
        }
        r
    }

    fn ask(target: f64) -> Ask {
        Ask { target_fps: target, prefer: Prefer::Balanced, measured_only: false, upscalers: None }
    }

    fn set<'a>(p: &'a Proposal, key: &str) -> Option<&'a Change> {
        p.changes.iter().find(|c| c.key == key)
    }

    const AMD: &str = "AMD Radeon RX 7800 XT";
    const RTX: &str = "NVIDIA GeForce RTX 4070";

    #[test]
    fn a_reachable_target_cuts_the_dearest_measured_option_first() {
        // GI at ultra takes 60% of the frame in the table: one step reaches 55 from 40.
        let config = [("upscaler", "fsr"), ("upscaler_mode", "native"), ("frame_rate", "60"), ("global_illumination_quality", "ultra")];
        let r = result(AMD, "0x1002", 40.0, Some(25.0), &config);
        let mut a = ask(55.0);
        a.measured_only = true;
        let p = propose(&r, &a).unwrap();
        let gi = set(&p, "global_illumination_quality").expect("GI changed");
        assert_eq!((gi.from.as_str(), gi.to.as_str(), gi.basis, gi.reason), ("ultra", "default", Basis::Measured, "gpu"));
        assert!(p.reachable, "{p:?}");
        assert!(p.predicted_fps >= 55.0 && p.predicted_fps <= 60.0, "{p:?}");
        assert!(set(&p, "upscaler").is_none(), "FSR stays on AMD: {p:?}");
        assert_eq!(p.basis, Basis::Measured);
    }

    #[test]
    fn headroom_gives_the_picture_back() {
        // Far over the target at performance: the mode goes back up as far as it fits.
        let config = [("upscaler", "fsr"), ("upscaler_mode", "performance"), ("frame_rate", "60")];
        let r = result(AMD, "0x1002", 60.0, Some(8.0), &config);
        let p = propose(&r, &ask(60.0)).unwrap();
        let mode = set(&p, "upscaler_mode").expect("the mode moved");
        assert_eq!((mode.to.as_str(), mode.reason), ("native", "headroom"));
        assert!(p.reachable);
        assert_eq!(p.limit, "cap");
    }

    #[test]
    fn the_titles_options_never_go_over_what_the_run_had() {
        // Just under the target: a step of the mode, and no shadows raised with what is left.
        let config = [("upscaler", "fsr"), ("upscaler_mode", "native"), ("frame_rate", "60")];
        for (fps, card_ms) in [(28.7, 34.1), (60.0, 5.0)] {
            let p = propose(&result(AMD, "0x1002", fps, Some(card_ms), &config), &ask(30.0)).unwrap();
            assert!(p.reachable, "{p:?}");
            assert!(p.changes.iter().all(|c| c.key == UPSCALER_MODE), "{p:?}");
        }
    }

    #[test]
    fn an_unreachable_target_says_so_and_why() {
        // Bound by the processor: the card waits half the frame, no setting of it helps.
        let config = [("upscaler", "fsr"), ("upscaler_mode", "native"), ("frame_rate", "60")];
        let r = result(AMD, "0x1002", 30.0, Some(15.0), &config);
        let p = propose(&r, &ask(60.0)).unwrap();
        assert!(!p.reachable);
        assert_eq!(p.limit, "cpu");
        assert!(set(&p, "upscaler_mode").is_none(), "{p:?}");
        // Bound by the card, everything measured spent: the most it can, still short.
        let config = [("upscaler", "fsr"), ("upscaler_mode", "native"), ("frame_rate", "30")];
        let r = result(AMD, "0x1002", 20.0, Some(50.0), &config);
        let mut a = ask(120.0);
        a.measured_only = true;
        let p = propose(&r, &a).unwrap();
        assert!(!p.reachable);
        assert_eq!(p.limit, "gpu");
        assert_eq!(set(&p, "upscaler_mode").map(|c| c.to.as_str()), Some("ultra performance"));
        assert_eq!(set(&p, "frame_rate").map(|c| (c.to.as_str(), c.reason)), Some(("120", "cap")));
        assert!(p.changes.iter().all(|c| c.basis != Basis::Estimated), "{p:?}");
        assert!(propose(&r, &ask(0.0)).is_err());
    }

    #[test]
    fn frame_generation_is_never_turned_on_to_reach_the_target() {
        // Short of the target with nothing left to cut: still no frame generation.
        let config = [("upscaler", "fsr"), ("upscaler_mode", "ultra performance"), ("frame_rate", "60"), ("frame_generation", "off")];
        let r = result(AMD, "0x1002", 20.0, Some(50.0), &config);
        let p = propose(&r, &ask(DEFAULT_TARGET_FPS.into())).unwrap();
        assert!(!p.reachable);
        assert!(set(&p, "frame_generation").is_none(), "{p:?}");
        assert!(set(&p, "frame_generator").is_none(), "{p:?}");
    }

    #[test]
    fn frame_generation_on_is_proposed_off_and_its_card_time_not_counted() {
        let config = [("upscaler", "fsr"), ("upscaler_mode", "quality"), ("frame_rate", "60"), ("frame_generation", "2x"), ("frame_generator", "fsr")];
        let r = result(AMD, "0x1002", 25.0, Some(40.0), &config);
        let without = result(AMD, "0x1002", 25.0, Some(40.0), &config[..3]);
        let (p, q) = (propose(&r, &ask(30.0)).unwrap(), propose(&without, &ask(30.0)).unwrap());
        let fg = set(&p, "frame_generation").expect("frame generation off");
        assert_eq!((fg.from.as_str(), fg.to.as_str(), fg.basis, fg.reason), ("2x", "off", Basis::Rule, "fg"));
        assert!(p.notes.iter().any(|n| n.contains("frame generation") && n.contains("not counted")), "{p:?}");
        // The same prediction and the same other changes as the run without it.
        assert!((p.predicted_fps - q.predicted_fps).abs() < 1e-9, "{p:?} {q:?}");
        assert_eq!(p.changes[1..], q.changes[..]);
    }

    #[test]
    fn nvidia_gets_dlss_and_never_fsr() {
        let config = [("upscaler", "fsr"), ("upscaler_mode", "quality"), ("frame_rate", "60")];
        let r = result(RTX, "0x10de", 50.0, Some(19.0), &config);
        let p = propose(&r, &ask(60.0)).unwrap();
        let up = set(&p, "upscaler").expect("the upscaler changed");
        assert_eq!((up.to.as_str(), up.basis, up.reason), ("dlss", Basis::Rule, "vendor"));
        assert!(p.changes.iter().all(|c| c.to != "fsr"));
        // DLSS's files not here: the title's own, still never FSR.
        let mut a = ask(60.0);
        a.upscalers = Some(vec!["fsr".into()]);
        let p = propose(&r, &a).unwrap();
        assert_eq!(set(&p, "upscaler").map(|c| c.to.as_str()), Some("off"));
        assert!(p.changes.iter().all(|c| c.to != "fsr"), "{p:?}");
    }

    #[test]
    fn a_gtx_card_is_never_given_dlss_nor_fsr() {
        let config = [("upscaler", "default"), ("upscaler_mode", "default"), ("frame_rate", "30")];
        let r = result("NVIDIA GeForce GTX 1080 Ti", "0x10de", 25.0, Some(40.0), &config);
        let p = propose(&r, &ask(30.0)).unwrap();
        assert!(p.changes.iter().all(|c| c.to != "fsr" && c.to != "dlss"), "{p:?}");
        assert!(p.notes.iter().any(|n| n.contains("GTX")));
        // The layer's default would be FSR there: it is written off.
        assert_eq!(set(&p, "upscaler").map(|c| c.to.as_str()), Some("off"));
    }

    #[test]
    fn amd_is_never_given_dlss_and_intel_gets_fsr() {
        let config = [("upscaler", "dlss"), ("upscaler_mode", "native"), ("frame_rate", "60")];
        let r = result(AMD, "0x1002", 45.0, Some(22.0), &config);
        let p = propose(&r, &ask(60.0)).unwrap();
        assert_eq!(set(&p, "upscaler").map(|c| c.to.as_str()), Some("fsr"));
        assert!(p.changes.iter().all(|c| c.to != "dlss"));
        // Intel, the title's own upscaler: a move turns FSR on.
        let config = [("upscaler", "off"), ("upscaler_mode", "default"), ("frame_rate", "60")];
        let r = result("Intel(R) Arc(TM) B580 Graphics", "0x8086", 40.0, Some(25.0), &config);
        let p = propose(&r, &ask(60.0)).unwrap();
        assert_eq!(set(&p, "upscaler").map(|c| c.to.as_str()), Some("fsr"), "{p:?}");
        assert!(set(&p, "upscaler_mode").is_some_and(|c| c.reason == "gpu"), "{p:?}");
        assert_eq!(p.basis, Basis::Estimated, "the title's own size is an estimate");
    }

    #[test]
    fn estimates_come_only_after_measures_and_are_marked() {
        // Nothing measured to cut; an option at its dearest with an estimated cost.
        let config = [
            ("upscaler", "fsr"),
            ("upscaler_mode", "ultra performance"),
            ("frame_rate", "60"),
            ("volumetrics_raymarch_resolution_unclamped", "on"),
        ];
        let r = result(AMD, "0x1002", 50.0, Some(20.0), &config);
        let p = propose(&r, &ask(52.0)).unwrap();
        let v = set(&p, "volumetrics_raymarch_resolution_unclamped").expect("cut by its estimate");
        assert_eq!((v.to.as_str(), v.basis), ("default", Basis::Estimated));
        assert_eq!(p.basis, Basis::Estimated);
        let mut a = ask(52.0);
        a.measured_only = true;
        let p = propose(&r, &a).unwrap();
        assert!(set(&p, "volumetrics_raymarch_resolution_unclamped").is_none());
        assert!(!p.reachable);
    }

    #[test]
    fn quality_first_never_goes_to_ultra_performance() {
        let config = [("upscaler", "dlss"), ("upscaler_mode", "native"), ("frame_rate", "60")];
        let r = result(RTX, "0x10de", 20.0, Some(50.0), &config);
        let mut a = ask(60.0);
        a.prefer = Prefer::Quality;
        a.measured_only = true;
        let p = propose(&r, &a).unwrap();
        assert_eq!(set(&p, "upscaler_mode").map(|c| c.to.as_str()), Some("performance"));
        assert!(!p.reachable);
    }

    #[test]
    fn quality_first_still_leaves_ultra_performance_where_there_is_room() {
        let config = [("upscaler", "fsr"), ("upscaler_mode", "ultra performance"), ("frame_rate", "60")];
        let r = result(AMD, "0x1002", 60.0, Some(8.0), &config);
        let mut a = ask(60.0);
        a.prefer = Prefer::Quality;
        let p = propose(&r, &a).unwrap();
        assert!(set(&p, "upscaler_mode").is_some_and(|c| c.reason == "headroom"), "{p:?}");
    }

    #[test]
    fn a_run_at_the_titles_own_cap_is_not_taken_for_the_processors_limit() {
        let config = [("upscaler", "fsr"), ("upscaler_mode", "quality")];
        let r = result(AMD, "0x1002", 30.0, Some(12.0), &config);
        let p = propose(&r, &ask(60.0)).unwrap();
        assert!(p.reachable, "{p:?}");
        assert_eq!(set(&p, "frame_rate").map(|c| c.to.as_str()), Some("60"));
    }

    #[test]
    fn a_full_card_gets_textures_a_level_down() {
        let config = [("upscaler", "fsr"), ("upscaler_mode", "quality"), ("frame_rate", "60")];
        let mut r = result(AMD, "0x1002", 60.0, Some(14.0), &config);
        r.set("vram_used_max_mb", 7900);
        r.set("vram_budget_mb", 8000);
        let p = propose(&r, &ask(60.0)).unwrap();
        let t = set(&p, "texture_detail").expect("textures down");
        assert_eq!((t.to.as_str(), t.basis, t.reason), ("1 level down", Basis::Estimated, "vram"));
    }

    #[test]
    fn a_run_that_did_not_finish_is_refused() {
        let mut r = result(AMD, "0x1002", 60.0, None, &[]);
        r.set("status", "no_world");
        assert!(propose(&r, &ask(60.0)).unwrap_err().contains("did not finish"));
    }

    #[test]
    fn the_measured_factors_come_from_the_cost_table() {
        let (q, b) = factor(UPSCALER_MODE, "native", "quality").unwrap();
        assert_eq!(b, Basis::Measured);
        assert!((q - (1.0 - 0.214)).abs() < 1e-9);
        let (gi, _) = factor("global_illumination_quality", "default", "ultra").unwrap();
        assert!((gi - 1.601).abs() < 1e-9);
        let (uq, b) = factor(UPSCALER_MODE, "native", "ultra quality").unwrap();
        assert_eq!(b, Basis::Estimated);
        assert!(uq > q && uq < 1.0);
        assert!(factor("global_illumination_quality", "default", "high").is_none());
        assert_eq!(vendor_of("0x10de"), Vendor::Nvidia);
        assert_eq!(vendor_of("0x1002"), Vendor::Amd);
        assert_eq!(vendor_of("8086"), Vendor::Intel);
        assert_eq!(vendor_of(""), Vendor::Other);
    }

    #[test]
    fn the_text_has_a_set_line_a_change() {
        let config = [("upscaler", "fsr"), ("upscaler_mode", "native"), ("frame_rate", "60"), ("global_illumination_quality", "ultra")];
        let r = result(AMD, "0x1002", 40.0, Some(25.0), &config);
        let text = text(&propose(&r, &ask(55.0)).unwrap());
        assert!(text.starts_with("autoconfig\t1\ntarget_fps\t55\nmeasured_fps\t40.0\n"), "{text}");
        assert!(text.contains("\nset\tglobal_illumination_quality\tdefault\tultra\tmeasured\tgpu\n"), "{text}");
        assert!(text.contains("\nreachable\tyes\n"));
    }
}
