//! `clancy autoconfig`: from a benchmark's result and the options' costs
//! (`clancy_game::cost`), the settings that reach a frame rate, proposed and
//! not written.
//!
//! Where the run already made the target nothing is taken away: at most the
//! upscaler's mode goes up, only on card time the run left idle and only
//! where the card's memory has room. Under the target, first what costs much
//! and barely shows ([`CUTS`]: the title's lighting, reflections, shadows and
//! effects at ultra, to high), the dearest first; then the upscaler's mode, a
//! step at a time, no lower than [`Prefer`] allows; then the cuts no longer
//! needed are taken back. A target out of reach does not get every cut: the
//! proposal stops where [`Prefer::Quality`] does and says how far that goes.
//!
//! Textures, distances, levels of detail and streaming ([`NEVER`]) are never
//! touched, whatever the target or the card's memory.
//!
//! The model is anchored on the run: with nothing changed the prediction is
//! the frame rate measured. The table's shares were each measured alone over
//! one base, so those of the title's options add up; the render size scales
//! the whole: `mode x (1 + sum of the shares)`. A change moves the frame by
//! as much as it moves the card's time. The processor is not modelled: where
//! the card waited in the run, no option of the card's raises the frame rate.
//!
//! The upscaler follows the card's maker: DLSS on an NVIDIA RTX, FSR on AMD
//! and Intel; never FSR on an NVIDIA card nor DLSS on another. Frame
//! generation is never a way to the target.

use clancy_game::cost::{self, Level, Source};

use super::result::BenchResult;

/// The frame rate aimed at when none is asked for and the player has not raised the cap: the
/// cap the layer gives the title's frames where nobody chose one (30 since 2.0).
pub(crate) const DEFAULT_TARGET_FPS: u32 = clancy_game::settings::DEFAULT_FRAME_RATE;

/// The frame rate to aim at: the one asked for (`--target-fps`), else the player's own frame-rate
/// cap as the run had it (the result's `frame_rate`: the file's value, or the variable's where one
/// fixed it), else [`DEFAULT_TARGET_FPS`] where the cap was left at default. A cap past the
/// command's range (a variable can say 1 to 1000) is aimed at as far as the range goes.
pub(crate) fn target_for(r: &BenchResult, asked: Option<u32>) -> f64 {
    if let Some(target) = asked {
        return f64::from(target);
    }
    r.config()
        .find(|(key, _)| *key == "frame_rate")
        .and_then(|(_, value)| value.trim().parse::<f64>().ok())
        .filter(|cap| cap.is_finite() && *cap >= 1.0)
        .map_or(f64::from(DEFAULT_TARGET_FPS), |cap| cap.clamp(MIN_TARGET_FPS, MAX_TARGET_FPS))
}

/// The range of a target (`--target-fps`).
const MIN_TARGET_FPS: f64 = 10.0;
const MAX_TARGET_FPS: f64 = 240.0;

/// How low the upscaler's mode may go for the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub(crate) enum Prefer {
    /// No lower than the quality mode.
    Quality,
    /// No lower than the performance mode.
    Balanced,
    /// Down to ultra performance: a clearly softer picture.
    Performance,
}

impl Prefer {
    /// The lowest mode, by its place in [`MODES`].
    const fn floor(self) -> usize {
        match self {
            Prefer::Quality => 3,
            Prefer::Balanced => 1,
            Prefer::Performance => 0,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Prefer::Quality => "quality",
            Prefer::Balanced => "balanced",
            Prefer::Performance => "performance",
        }
    }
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
    /// A cost measured on this card's model at this output size.
    Measured,
    /// Any other: a cost measured on another card or size, a level of the
    /// table, or a value between two measured ones.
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

/// The card and the output size of the table's measures.
const REFERENCE_CARD: &str = "RX 7800 XT";
const REFERENCE_SIZE: (u32, u32) = (2560, 1440);

/// The steps the frame-rate cap takes (the settings' `frame_rate` choices).
const CAPS: [u32; 5] = [30, 40, 60, 120, 240];

/// The title's own value of the output size left at `default` (its log line of its own values).
/// The frame-rate cap left at `default` is not the title's own: it is the layer's
/// ([`DEFAULT_TARGET_FPS`]).
const TITLE_SIZE: (u32, u32) = (3840, 2160);

/// The goal over the target: the noise of one run and some.
const MARGIN: f64 = 1.05;

/// Under this part of the frame, the card waited for something else.
const CARD_BUSY: f64 = 0.85;

/// The part of the card's memory budget a proposal may fill: past it the
/// title's textures come late.
const VRAM_ROOM: f64 = 0.90;

/// The cost table's amounts whose second number is the share of the frame, in %.
const FRAME_SHARES: [&str; 2] = ["run_delta", "run_gpu"];

const MODE: &str = "upscaler_mode";

/// The upscaler's modes, lowest render size first, each side as a part of the output's.
const MODES: [(&str, f64); 6] = [
    ("ultra performance", 1.0 / 3.0),
    ("performance", 0.5),
    ("balanced", 0.58),
    ("quality", 2.0 / 3.0),
    ("ultra quality", 0.77),
    ("native", 1.0),
];
const QUALITY_MODE: usize = 3;

/// An option of the title's a proposal may lower.
struct Cut {
    key: &'static str,
    from: &'static str,
    to: &'static str,
    /// The part of the measured share of `from` the step to `to` gives back: the table measured
    /// ultra over the title's own value, which is high for some, and lower for others.
    part: f64,
    /// The message `autoconfig.effect.<id>`: what changes in the picture.
    effect: &'static str,
}

const fn ultra(key: &'static str, part: f64, effect: &'static str) -> Cut {
    Cut { key, from: "ultra", to: "high", part, effect }
}

/// Every option the proposal may lower, and how far: none of these moves a
/// distance, a level of detail or a texture.
const CUTS: &[Cut] = &[
    ultra("global_illumination_quality", 0.5, "lighting"),
    ultra("lighting_quality", 1.0, "lighting"),
    ultra("reflection_quality", 1.0, "reflections"),
    ultra("mirror_quality", 1.0, "reflections"),
    ultra("rt_local_shadows", 1.0 / 3.0, "shadows"),
    ultra("rt_directional_shadows", 1.0 / 3.0, "shadows"),
    ultra("local_shadow_quality", 1.0, "shadows"),
    ultra("directional_shadow_quality", 1.0, "shadows"),
    ultra("shadow_soft_shadows", 1.0, "shadows"),
    ultra("shadow_grass_shadows", 1.0, "shadows"),
    ultra("shadow_alpha_shadow_quality", 1.0, "shadows"),
    ultra("bvh_quality", 1.0, "shadows"),
    ultra("volumetrics_quality", 1.0, "effects"),
    ultra("volumetrics_lighting_quality", 1.0, "effects"),
    Cut { key: "volumetrics_raymarch_resolution_unclamped", from: "on", to: "off", part: 1.0, effect: "effects" },
    ultra("water_quality", 1.0, "effects"),
    ultra("water_lighting_quality", 1.0, "effects"),
    ultra("particle_quality", 1.0, "effects"),
];

/// Options no proposal touches, whatever the target or the card's memory: a
/// lower value makes textures late or blurred, or things appear and change
/// in sight.
pub(crate) const NEVER: &[&str] = &[
    "card_budget",
    "decoration_texture_shift",
    "grass_lod",
    "hair_gpu_memory_budget",
    "imposter_quality",
    "object_detail_distance",
    "people_props_texture_limit",
    "people_texture_limit",
    "rt_lod_light_shadows",
    "small_cull_threshold",
    "stream_budget",
    "texture_detail",
    "texture_distance_all",
    "texture_distance_buildings",
    "texture_distance_distant",
    "texture_distance_far_1",
    "texture_distance_far_2",
    "texture_distance_far_3",
    "texture_distance_far_4",
    "texture_distance_hd_models",
    "texture_distance_high_mat",
    "texture_distance_lone_hd",
    "texture_distance_low_mat",
    "texture_distance_medium_mat",
    "texture_distance_objects",
    "texture_level_bias",
    "texture_quality",
    "texture_streaming_quality",
    "texture_upgrades_a_frame",
    "tree_quality",
    "tree_tessellation_enabled",
    "vehicle_hd_count",
    "vehicle_lod_bias",
    "vehicle_texture_limit",
    "weapon_texture_limit",
];

/// The part of the frame the step from an option's dearest value to high
/// stands for where the table has a level and no number: low in each level's
/// band, as the runs that measured such steps found less than their noise.
const fn level_share(level: Level) -> f64 {
    match level {
        Level::None => 0.0,
        Level::Low => 0.005,
        Level::Medium => 0.015,
        Level::High => 0.03,
    }
}

/// The measured numbers of a value's row: the share of the frame, and the card's memory in MB
/// where the row has it.
fn measured(key: &str, value: &str) -> Option<(f64, Option<f64>)> {
    let row = cost::COSTS.iter().find(|c| c.key == key && c.value == value && c.source == Source::Measured)?;
    let amount = row.amount.filter(|a| FRAME_SHARES.contains(&a.id))?;
    Some((amount.numbers.get(1)? / 100.0, amount.numbers.get(2).copied()))
}

/// A mode's factor on the card's time and its card memory in MB, both over native and as
/// measured at [`REFERENCE_SIZE`]; and whether it was measured or lies between two that were.
fn mode_cost(mode: usize) -> Option<(f64, f64, Basis)> {
    let (name, side) = MODES[mode];
    if name == "native" {
        return Some((1.0, 0.0, Basis::Measured));
    }
    if let Some((share, memory)) = measured(MODE, name) {
        return Some((1.0 + share, memory?, Basis::Measured));
    }
    let (share, memory) = measured(MODE, "quality")?;
    // Between quality and native by the pixels drawn.
    let between = (1.0 - side * side) / (1.0 - MODES[QUALITY_MODE].1.powi(2));
    Some((1.0 + share * between, memory? * between, Basis::Estimated))
}

/// What an option at `value` adds to the frame over the title's own value, and what the cut
/// takes off it, as parts of the frame; and the cut's basis.
fn cut_shares(cut: &Cut, value: &str) -> (f64, f64, Basis) {
    match measured(cut.key, cut.from) {
        Some((share, _)) if value == cut.from => {
            (share, share * cut.part, if cut.part == 1.0 { Basis::Measured } else { Basis::Estimated })
        }
        Some((share, _)) if value == cut.to => (share * (1.0 - cut.part), 0.0, Basis::Estimated),
        None if value == cut.from => {
            let share = cost::of(cut.key, Some(value)).map_or(0.0, |c| level_share(c.levels[0]));
            (share, share, Basis::Estimated)
        }
        _ => (0.0, 0.0, Basis::Estimated),
    }
}

/// What the player asked for.
#[derive(Clone, Debug)]
pub(crate) struct Ask {
    pub target_fps: f64,
    pub prefer: Prefer,
    /// Only steps whose own cost the table has a number for.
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
    /// generation off), `gpu` (to reach the target), `headroom` (a sharper
    /// picture on card time the run left idle).
    pub reason: &'static str,
    /// The message `autoconfig.effect.<id>`.
    pub effect: &'static str,
}

/// A line for the player: the message `autoconfig.note.<id>` and what goes in it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Note {
    pub id: &'static str,
    pub args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Proposal {
    pub target_fps: f64,
    pub measured_fps: f64,
    pub predicted_fps: f64,
    /// The run made the target, or the prediction passes it by [`MARGIN`].
    pub reachable: bool,
    /// The worst basis of the figures the prediction used.
    pub basis: Basis,
    /// What holds the predicted frame rate: `gpu`, `cpu`, `cap`.
    pub limit: &'static str,
    pub changes: Vec<Change>,
    pub notes: Vec<Note>,
}

/// The run's option values a proposal starts from.
struct Run {
    /// ms a frame.
    frame: f64,
    card: f64,
    /// At the frame-rate cap.
    capped: bool,
    /// That cap is under the target and proposed higher.
    lifted: bool,
    /// The upscaler's mode, where it is one of [`MODES`].
    mode: Option<usize>,
    /// The cuts open in the run: which, what its option adds and what the
    /// cut takes off, and the cut's basis.
    cuts: Vec<(&'static Cut, f64, f64, Basis)>,
    /// What the options add in the run, summed.
    shares: f64,
}

/// A proposal in the making: the cuts taken (by their place in
/// [`Run::cuts`]) and the mode.
#[derive(Clone, Debug, PartialEq)]
struct Plan {
    cut: Vec<bool>,
    mode: Option<usize>,
}

impl Run {
    fn plan(&self) -> Plan {
        Plan { cut: vec![false; self.cuts.len()], mode: self.mode }
    }

    /// The card waited in the run, and not at the cap.
    fn waits(&self) -> bool {
        !self.capped && self.card < CARD_BUSY * self.frame
    }

    /// The frame of `plan` in ms, the cap apart.
    fn frame_of(&self, plan: &Plan) -> f64 {
        if *plan == self.plan() && !self.lifted {
            return self.frame;
        }
        let factor = |mode: Option<usize>| mode.and_then(mode_cost).map_or(1.0, |m| m.0);
        let off: f64 = self.cuts.iter().zip(&plan.cut).filter(|(_, taken)| **taken).map(|(c, _)| c.2).sum();
        let scale = factor(plan.mode) * (1.0 + self.shares - off) / (factor(self.mode) * (1.0 + self.shares));
        let card = self.card * scale;
        if self.card >= CARD_BUSY * self.frame {
            // The card is the frame: what it saves, the frame saves.
            (self.frame + card - self.card).max(card)
        } else if self.capped {
            card / CARD_BUSY
        } else {
            self.frame.max(card / CARD_BUSY)
        }
    }

    /// The plan that reaches `goal` ms a frame going no lower than `floor`,
    /// or the most that does not.
    fn toward(&self, goal: f64, floor: usize, moves: bool, allowed: impl Fn(Basis) -> bool) -> Plan {
        let mut plan = self.plan();
        if self.waits() {
            return plan;
        }
        let mut order: Vec<usize> = (0..self.cuts.len()).filter(|&i| self.cuts[i].2 > 0.0 && allowed(self.cuts[i].3)).collect();
        order.sort_by(|&a, &b| self.cuts[b].2.total_cmp(&self.cuts[a].2));
        for &i in &order {
            if self.frame_of(&plan) <= goal {
                break;
            }
            plan.cut[i] = true;
        }
        while moves && self.frame_of(&plan) > goal {
            // (Only a mode that draws in less time: the next one allowed.)
            let Some(at) = plan.mode else { break };
            let Some(next) = (floor..at).rev().find(|&m| mode_cost(m).is_some_and(|c| allowed(c.2))) else { break };
            plan.mode = Some(next);
        }
        // What a step of the mode made needless comes back, the lightest first.
        if plan.mode != self.mode && self.frame_of(&plan) <= goal {
            for &i in order.iter().rev() {
                if plan.cut[i] {
                    let mut back = plan.clone();
                    back.cut[i] = false;
                    if self.frame_of(&back) <= goal {
                        plan = back;
                    }
                }
            }
        }
        plan
    }
}

/// `WxH` in pixels; the title's own size for `default`.
fn size_of(text: &str) -> Option<(u32, u32)> {
    if text == "default" {
        return Some(TITLE_SIZE);
    }
    let (w, h) = text.split_once('x')?;
    let size = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    ((1..=16384).contains(&size.0) && (1..=16384).contains(&size.1)).then_some(size)
}

/// The proposal for result `r`.
pub(crate) fn propose(r: &BenchResult, ask: &Ask) -> Result<Proposal, String> {
    if r.get("status") != Some("ok") {
        return Err(format!("the run did not finish (status {})", r.get("status").unwrap_or("-")));
    }
    let fps = r.number("fps_avg").filter(|f| (1.0..=1000.0).contains(f)).ok_or("the result has no plausible fps_avg")?;
    if !(1.0..=1000.0).contains(&ask.target_fps) {
        return Err("the target is not a frame rate".to_owned());
    }
    let target = ask.target_fps;
    let frame = 1000.0 / fps;
    let config: std::collections::HashMap<&str, &str> = r.config().collect();
    let value = |key: &str| config.get(key).copied().unwrap_or("default");
    let card_name = r.get("card").unwrap_or("-");
    let mut notes: Vec<Note> = Vec::new();
    let mut note = |id: &'static str, args: &[&dyn std::fmt::Display]| {
        notes.push(Note { id, args: args.iter().map(|a| a.to_string()).collect() });
    };
    let mut changes = Vec::new();

    // Where the costs come from: always said.
    let size = size_of(r.get("resolution").unwrap_or("default"));
    let size_text = size.map_or_else(|| r.get("resolution").unwrap_or("-").to_owned(), |(w, h)| format!("{w}x{h}"));
    let reference = card_name.to_ascii_uppercase().contains(REFERENCE_CARD) && size == Some(REFERENCE_SIZE);
    let here = |b: Basis| if b == Basis::Measured && !reference { Basis::Estimated } else { b };
    if reference {
        note("costs_same", &[]);
    } else {
        note("costs_other", &[&card_name, &size_text]);
    }

    // The frame-rate cap, and whether the target is made.
    let cap = match value("frame_rate") {
        "default" => Some(f64::from(DEFAULT_TARGET_FPS)),
        v => v.parse::<f64>().ok().filter(|c| (1.0..=1000.0).contains(c)),
    };
    let capped = cap.is_some_and(|c| fps >= 0.97 * c);
    let met = fps >= target * 0.995 || (capped && cap.is_some_and(|c| c >= target));

    // The upscaler by the card's maker: DLSS needs an RTX card.
    let vendor = vendor_of(r.get("vendor").unwrap_or(""));
    let rtx = vendor == Vendor::Nvidia && card_name.to_ascii_uppercase().contains("RTX");
    let runs = |name: &str| ask.upscalers.as_ref().is_none_or(|list| list.iter().any(|u| u.trim().eq_ignore_ascii_case(name)));
    let own = match vendor {
        Vendor::Nvidia => (rtx && runs("dlss")).then_some("dlss"),
        _ => runs("fsr").then_some("fsr"),
    };
    let asked = value("upscaler");
    let effective = match asked {
        // The layer's default: DLSS where the card has it, else FSR.
        "default" if own == Some("dlss") => "dlss",
        "default" if vendor == Vendor::Nvidia || own.is_some() => "fsr",
        "default" => "off",
        other => other,
    };
    let foreign = matches!(effective, "dlss" | "fsr") && Some(effective) != own;
    // The title's own upscaler renders at two thirds: quality's size.
    let title_own = !matches!(effective, "dlss" | "fsr" | "dittosr" | "xess");
    let mode = if title_own {
        Some(QUALITY_MODE)
    } else {
        let now = if value(MODE) == "default" { "performance" } else { value(MODE) };
        MODES.iter().position(|(name, _)| *name == now)
    };

    // The card's time; without it, the frame's stands for it.
    let card = r.number("card_ms_avg").filter(|m| *m > 0.0 && *m < 10_000.0);
    if card.is_none() {
        note("no_card_time", &[]);
    }
    let mut cuts = Vec::new();
    let mut shares = 0.0;
    for cut in CUTS {
        let (adds, off, basis) = cut_shares(cut, value(cut.key));
        shares += adds;
        if value(cut.key) == cut.from {
            cuts.push((cut, adds, off, basis));
        }
    }
    let run = Run { frame, card: card.unwrap_or(frame).min(frame), capped, lifted: capped && !met, mode, cuts, shares };
    let allowed = |b: Basis| b != Basis::Estimated || !ask.measured_only;

    // The card's memory: what a mode asks over the run's, by the pixels of this output.
    let used = r.number("vram_used_max_mb").filter(|m| *m > 0.0);
    let budget = r.number("vram_budget_mb").filter(|m| *m > 0.0);
    let pixels = size.map(|(w, h)| f64::from(w) * f64::from(h) / (f64::from(REFERENCE_SIZE.0) * f64::from(REFERENCE_SIZE.1)));
    let fits = |to: usize| match (used, budget, pixels, run.mode.and_then(mode_cost), mode_cost(to)) {
        (Some(used), Some(budget), Some(pixels), Some(now), Some(then)) => used + (then.1 - now.1) * pixels.max(1.0) <= VRAM_ROOM * budget,
        _ => false,
    };

    let mut plan = run.plan();
    let mut new_cap = cap;
    if met {
        note("met", &[&format!("{fps:.0}")]);
        // A sharper picture only on card time the run left idle, and where its memory has room.
        if !title_own && !foreign {
            while let Some(at) = plan.mode {
                let next = (at + 1..MODES.len()).find(|&m| mode_cost(m).is_some_and(|c| allowed(c.2)));
                let Some(next) = next else { break };
                let up = Plan { mode: Some(next), ..plan.clone() };
                if run.frame_of(&up) > run.frame * 1.001 || !fits(next) {
                    break;
                }
                plan = up;
            }
        }
    } else {
        // Frame generation is not a way to the target: proposed off, and what it frees not counted.
        let fg = value("frame_generation");
        if !matches!(fg, "default" | "off") {
            changes.push(Change { key: "frame_generation".into(), from: fg.into(), to: "off".into(), basis: Basis::Rule, reason: "fg", effect: "fg" });
        }
        if cap.is_none_or(|c| c < target) {
            let step = CAPS.iter().copied().find(|&c| f64::from(c) >= target).unwrap_or(240);
            changes.push(Change {
                key: "frame_rate".into(),
                from: value("frame_rate").into(),
                to: step.to_string(),
                basis: Basis::Rule,
                reason: "cap",
                effect: "cap",
            });
            new_cap = Some(f64::from(step));
        }
        // With no upscaler of this card's maker to propose, the mode stays too.
        let moves = own.is_some() || matches!(effective, "dittosr" | "xess");
        if !moves {
            note("no_upscaler", &[]);
        }
        let goal = 1000.0 / (target * MARGIN);
        let made = |prefer: Prefer| run.toward(goal, prefer.floor(), moves, allowed);
        let fps_of = |plan: &Plan| 1000.0 / run.frame_of(plan);
        plan = made(ask.prefer);
        if run.waits() {
            note("cpu", &[]);
        } else if fps_of(&plan) < target {
            // Out of reach this way: not every cut for nothing, but what the picture hardly shows.
            plan = made(Prefer::Quality);
            note("short", &[&format!("{:.0}", fps_of(&plan)), &format!("{target:.0}")]);
            let lower = [Prefer::Balanced, Prefer::Performance].into_iter().filter(|p| *p > ask.prefer);
            for prefer in lower {
                let further = made(prefer);
                if run.frame_of(&further) <= goal {
                    let mode = further.mode.map_or("-", |m| MODES[m].0);
                    note("further", &[&prefer.as_str(), &mode, &format!("{:.0}", fps_of(&further))]);
                    break;
                }
            }
        } else if run.frame_of(&plan) > goal {
            note("close", &[&format!("{:.0}", fps_of(&plan))]);
        }
        if foreign && let Some(own) = own {
            changes.push(Change { key: "upscaler".into(), from: asked.into(), to: own.into(), basis: Basis::Rule, reason: "vendor", effect: "upscaler" });
        } else if title_own && plan.mode != run.mode && let Some(own) = own {
            changes.push(Change { key: "upscaler".into(), from: asked.into(), to: own.into(), basis: Basis::Rule, reason: "gpu", effect: "upscaler" });
        }
    }

    // The changes, and what the prediction rests on.
    let mut basis = if run.lifted || changes.iter().any(|c| c.key == "upscaler") { Basis::Estimated } else { Basis::Measured };
    for ((cut, _, _, rests), _) in run.cuts.iter().zip(&plan.cut).filter(|(_, taken)| **taken) {
        basis = basis.max(here(*rests));
        changes.push(Change {
            key: cut.key.into(),
            from: value(cut.key).into(),
            to: cut.to.into(),
            basis: here(*rests),
            reason: "gpu",
            effect: cut.effect,
        });
    }
    if plan.mode != run.mode
        && let (Some(from), Some(to)) = (run.mode, plan.mode)
    {
        let step = [from, to].iter().filter_map(|&m| mode_cost(m)).map(|c| c.2).max().unwrap_or(Basis::Estimated);
        // Up, the card's memory decides too, by a room that was judged, not measured.
        let step = if title_own || to > from { Basis::Estimated } else { here(step) };
        basis = basis.max(step);
        if to > from {
            note("vram_room", &[&format!("{:.0}", VRAM_ROOM * 100.0)]);
        }
        changes.push(Change {
            key: MODE.into(),
            from: value(MODE).into(),
            to: MODES[to].0.into(),
            basis: step,
            reason: if to < from { "gpu" } else { "headroom" },
            effect: match to {
                _ if to > from => "mode_up",
                0 | 1 => "mode_low",
                _ => "mode_down",
            },
        });
    }
    // Nothing of the forbidden list, whatever the lists above come to hold.
    changes.retain(|c| !NEVER.contains(&c.key.as_str()));
    if !matches!(value("frame_generation"), "default" | "off") {
        note("fg_not_counted", &[]);
    }
    if plan != run.plan() && !met {
        note("cpu_unknown", &[]);
    }
    if let (Some(used), Some(budget)) = (used, budget)
        && used >= 0.95 * budget
    {
        note("vram_full", &[&format!("{used:.0}"), &format!("{budget:.0}")]);
    }
    // A variable wins over what the launcher would write.
    for part in r.get("by_variable").unwrap_or("").split(',') {
        if let Some((key, var)) = part.split_once('=')
            && changes.iter().any(|c| c.key == key)
        {
            note("variable", &[&key, &var]);
        }
    }
    let free = 1000.0 / run.frame_of(&plan);
    // (With nothing changed, what was measured.)
    let predicted = if plan == run.plan() && !run.lifted { fps } else { new_cap.map_or(free, |c| free.min(c)) };
    let limit = if run.waits() {
        "cpu"
    } else if new_cap.is_some_and(|c| predicted >= 0.97 * c) {
        "cap"
    } else {
        "gpu"
    };
    Ok(Proposal {
        target_fps: target,
        measured_fps: fps,
        predicted_fps: predicted,
        reachable: met || (predicted >= target && free >= target * MARGIN),
        basis,
        limit,
        changes,
        notes,
    })
}

/// The command's output in the language shown: `key<TAB>value` lines, a `set` line a change
/// (`set<TAB>key<TAB>value<TAB>was<TAB>basis<TAB>reason<TAB>what changes in the picture`) and a
/// `note<TAB>id<TAB>text` line each.
pub(crate) fn text(p: &Proposal) -> String {
    let clean = |s: &str| s.replace(['\t', '\r', '\n'], " ");
    let mut out = String::from("autoconfig\t1\n");
    out.push_str(&format!("target_fps\t{}\n", p.target_fps));
    out.push_str(&format!("measured_fps\t{:.1}\n", p.measured_fps));
    out.push_str(&format!("predicted_fps\t{:.1}\n", p.predicted_fps));
    out.push_str(&format!("reachable\t{}\n", if p.reachable { "yes" } else { "no" }));
    out.push_str(&format!("basis\t{}\n", p.basis.as_str()));
    out.push_str(&format!("limit\t{}\n", p.limit));
    for c in &p.changes {
        let effect = clancy_core::i18n::format(&format!("autoconfig.effect.{}", c.effect), &[]);
        let line = [&c.key, &c.to, &c.from, c.basis.as_str(), c.reason, &effect].map(clean).join("\t");
        out.push_str(&format!("set\t{line}\n"));
    }
    for n in &p.notes {
        let args: Vec<&dyn std::fmt::Display> = n.args.iter().map(|a| a as &dyn std::fmt::Display).collect();
        let said = clancy_core::i18n::format(&format!("autoconfig.note.{}", n.id), &args);
        out.push_str(&format!("note\t{}\t{}\n", n.id, clean(&said)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clancy_game::settings::SETTINGS;

    const AMD: (&str, &str) = ("AMD Radeon RX 7800 XT", "0x1002");
    const RTX: (&str, &str) = ("NVIDIA GeForce RTX 4060", "0x10de");
    const NATIVE: &[(&str, &str)] = &[("upscaler", "fsr"), ("upscaler_mode", "native"), ("frame_rate", "60"), ("resolution", "2560x1440")];

    /// A result as a run on `card` leaves it: `fps`, the card's time and its memory (used, budget).
    fn result(card: (&str, &str), fps: f64, card_ms: f64, vram: (u32, u32), config: &[(&str, &str)]) -> BenchResult {
        let mut r = BenchResult::new();
        r.set("status", "ok");
        r.set("card", card.0);
        r.set("vendor", card.1);
        r.set("fps_avg", fps);
        r.set("card_ms_avg", card_ms);
        r.set("vram_used_max_mb", vram.0);
        r.set("vram_budget_mb", vram.1);
        for (k, v) in config {
            if *k == "resolution" {
                r.set("resolution", v);
            }
            r.set(&format!("config.{k}"), v);
        }
        r
    }

    fn ask(target: f64, prefer: Prefer) -> Ask {
        Ask { target_fps: target, prefer, measured_only: false, upscalers: None }
    }

    fn quality(r: &BenchResult, target: f64) -> Proposal {
        propose(r, &ask(target, Prefer::Quality)).unwrap()
    }

    fn set<'a>(p: &'a Proposal, key: &str) -> Option<&'a Change> {
        p.changes.iter().find(|c| c.key == key)
    }

    fn to<'a>(p: &'a Proposal, key: &str) -> Option<&'a str> {
        set(p, key).map(|c| c.to.as_str())
    }

    fn noted(p: &Proposal, id: &str) -> bool {
        p.notes.iter().any(|n| n.id == id)
    }

    fn with<'a>(base: &[(&'a str, &'a str)], more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut all: Vec<_> = base.iter().copied().filter(|(k, _)| more.iter().all(|(m, _)| m != k)).collect();
        all.extend(more);
        all
    }

    /// Options with a rule of their own here: the render size, the upscaler, the cap and frame
    /// generation.
    const RULED: &[&str] = &[MODE, "upscaler", "frame_rate", "frame_generation"];

    const ROOM: (u32, u32) = (6000, 15000);

    // --- What may be touched ------------------------------------------------

    /// Options no proposal uses, looked at one by one: not the picture's cost, or a change the
    /// player would see at once. A new option goes in one of the four lists by hand.
    const NOT_USED: &[&str] = &[
        "advisor", "alpha_transmission", "antilag2", "async_compute_enabled", "controls", "crowd_density", "damage_models_enabled",
        "decal_quality", "deepsurface_quality", "depth_of_field", "desired_fps", "directional_screen_space_shadow_quality",
        "display_mode", "dlss_rr", "dlss_stabilise", "ds_haptics", "ds_lightbar", "ds_trigger_strength", "ds_triggers", "exposure", "fg_backend",
        "film_grain", "first_person", "flight_mouse", "fov_first_on_foot", "fov_first_vehicle", "fov_third_on_foot",
        "fov_third_vehicle", "frame_generator", "fsr4_model", "fsr_ray_regen", "fur_display_quality", "gamma", "gi_after_ultra", "graphics_quality_preset", "hair_simulation_quality",
        "haptics_gain", "hdr", "hdr_paper_white", "hdr_peak_nits", "heat_haze", "hud_placement", "hud_scale", "invert_y", "language",
        "lens_flares", "lens_flares_screen_res_div_exponent", "map_msaa", "mfg_unlocker", "motion_blur", "motion_blur_limit",
        "motion_blur_scale", "neural_rendering", "nvapi_cvv", "output", "panel_color", "panel_corner", "panel_opacity", "panel_scale",
        "panel_small_detail", "perf_overlay", "perf_warnings", "pom_quality", "prompts", "rain_fix", "reflex", "reflex_warp", "resolution",
        "rt_dynamic_shadows", "scaling_mode", "sensitivity", "shadow_alpha_tinted_shadows", "shadow_long_shadows",
        "shadow_particle_shadows", "sharpen_intensity", "ssro_sample_count", "stretch", "subsurface_scatter_quality",
        "sync_interval", "taa", "tessellation", "timecycle_quality", "title_denoisers", "traffic_density", "transfer_queues_enabled", "ultrawide_menus",
        "upscaler_sharpening", "vehicle_auto_center", "vignette", "vrs_enabled",
        "vsync", "water_reflection_res_x", "water_reflection_res_y", "water_reflection_ssr", "water_simulation_quality",
        "water_surface_wave_sim_quality", "water_tessellation_quality", "weather_fix", "wheel_invert", "world_height_shadow_quality",
    ];

    /// Every option of the settings file and of the cost table.
    fn catalogue() -> std::collections::BTreeSet<&'static str> {
        SETTINGS.iter().map(|s| s.key).chain(cost::COSTS.iter().map(|c| c.key)).collect()
    }

    #[test]
    fn every_option_is_in_one_list_and_a_new_one_is_put_in_one_by_hand() {
        let cuts: Vec<&str> = CUTS.iter().map(|c| c.key).collect();
        let unlisted: Vec<_> = catalogue()
            .into_iter()
            .filter(|k| [&cuts[..], NEVER, RULED, NOT_USED].iter().map(|l| l.iter().filter(|x| *x == k).count()).sum::<usize>() != 1)
            .collect();
        assert!(unlisted.is_empty(), "options in no list or in two (cuts, NEVER, RULED, NOT_USED): {unlisted:?}");
        for key in cuts.iter().chain(NEVER).chain(RULED) {
            assert!(catalogue().contains(key), "{key} is no option");
        }
    }

    #[test]
    fn what_names_a_texture_a_distance_or_a_level_of_detail_is_forbidden() {
        const WORDS: [&str; 13] =
            ["texture", "lod", "distance", "stream", "imposter", "tree", "mip", "cull", "hd_count", "budget", "detail", "grass_l", "draw_dist"];
        for key in catalogue() {
            if WORDS.iter().any(|w| key.contains(w)) && !key.starts_with("panel_") {
                assert!(NEVER.contains(&key), "{key} must be in NEVER");
            }
        }
    }

    #[test]
    fn the_cuts_are_values_the_options_take() {
        for cut in CUTS {
            let s = SETTINGS.iter().find(|s| s.key == cut.key).unwrap_or_else(|| panic!("{}", cut.key));
            for v in [cut.from, cut.to] {
                assert!(s.choices.iter().any(|c| c.text == v), "{} has no {v}", cut.key);
            }
        }
        let modes = SETTINGS.iter().find(|s| s.key == MODE).unwrap();
        for (i, (name, _)) in MODES.iter().enumerate() {
            assert!(modes.choices.iter().any(|c| c.text == *name) && mode_cost(i).is_some(), "{name}");
        }
    }

    #[test]
    fn nothing_forbidden_is_proposed_with_every_option_at_its_dearest_and_the_memory_full() {
        for card in [AMD, RTX] {
            for prefer in [Prefer::Quality, Prefer::Balanced, Prefer::Performance] {
                for target in [30.0, 60.0, 240.0] {
                    let mut config: Vec<(&str, &str)> =
                        SETTINGS.iter().map(|s| (s.key, s.choices.last().unwrap().text)).filter(|(k, _)| !RULED.contains(k) && *k != "resolution").collect();
                    config.extend([("upscaler", if card == AMD { "fsr" } else { "dlss" }), (MODE, "native"), ("frame_rate", "60")]);
                    let p = propose(&result(card, 15.0, 66.0, (7990, 8000), &config), &ask(target, prefer)).unwrap();
                    assert!(p.changes.iter().all(|c| !NEVER.contains(&c.key.as_str())), "{p:?}");
                    assert!(noted(&p, "vram_full"), "{p:?}");
                }
            }
        }
    }

    // --- The prediction -----------------------------------------------------

    #[test]
    fn nothing_changed_predicts_what_was_measured() {
        // The card's time under the frame's by less than the busy mark: still not at the target.
        let r = result(AMD, 27.0, 31.6, ROOM, &with(NATIVE, &[(MODE, "quality")]));
        let p = quality(&r, 30.0);
        assert!(p.changes.is_empty(), "{p:?}");
        assert_eq!(p.predicted_fps, 27.0);
        assert!(!p.reachable && noted(&p, "short"), "{p:?}");
    }

    #[test]
    fn the_shares_of_the_options_add_up_and_the_mode_scales_them() {
        let cuts: Vec<_> = CUTS.iter().filter(|c| ["local_shadow_quality", "directional_shadow_quality"].contains(&c.key)).collect();
        let listed: Vec<_> = cuts.iter().map(|c| cut_shares(c, "ultra")).collect();
        let shares: f64 = listed.iter().map(|c| c.0).sum();
        assert!((shares - 0.055).abs() < 1e-9, "{shares}");
        let run = Run {
            frame: 40.0,
            card: 40.0,
            capped: false,
            lifted: false,
            mode: Some(5),
            cuts: cuts.into_iter().zip(listed).map(|(c, (a, o, b))| (c, a, o, b)).collect(),
            shares,
        };
        let both = Plan { cut: vec![true, true], mode: Some(5) };
        assert!((run.frame_of(&both) - 40.0 / 1.055).abs() < 1e-9);
        let with_mode = Plan { mode: Some(3), ..both };
        assert!((run.frame_of(&with_mode) - 40.0 / 1.055 * 0.786).abs() < 1e-9);
        assert_eq!(run.frame_of(&run.plan()), 40.0);
    }

    #[test]
    fn a_change_is_reachable_only_with_room_over_the_target() {
        // One mode down gives some 32: over 30 by more than the margin.
        let p = quality(&result(AMD, 27.0, 37.0, ROOM, NATIVE), 30.0);
        assert!(p.reachable && p.predicted_fps > 31.5, "{p:?}");
        // On the edge: 30 to 31.5 is said, not promised.
        let p = quality(&result(AMD, 24.0, 1000.0 / 24.0, ROOM, NATIVE), 30.0);
        assert!((30.0..31.5).contains(&p.predicted_fps), "{p:?}");
        assert!(!p.reachable && noted(&p, "close"), "{p:?}");
    }

    // --- The order ----------------------------------------------------------

    #[test]
    fn what_barely_shows_goes_first_from_ultra_to_high_and_the_mode_stays() {
        let config = with(NATIVE, &[("global_illumination_quality", "ultra"), ("water_quality", "ultra")]);
        let p = quality(&result(AMD, 27.0, 37.0, ROOM, &config), 30.0);
        let gi = set(&p, "global_illumination_quality").expect("GI first");
        assert_eq!((gi.from.as_str(), gi.to.as_str(), gi.reason, gi.effect), ("ultra", "high", "gpu", "lighting"));
        // (Half of what was measured over medium: not a measure of this step.)
        assert_eq!(gi.basis, Basis::Estimated);
        assert_eq!(p.changes.len(), 1, "{p:?}");
        assert!(p.reachable, "{p:?}");
    }

    #[test]
    fn the_mode_goes_down_a_step_at_a_time_after_the_cuts() {
        let p = quality(&result(AMD, 28.0, 35.7, ROOM, NATIVE), 30.0);
        assert_eq!(to(&p, MODE), Some("ultra quality"));
        let mut a = ask(30.0, Prefer::Quality);
        a.measured_only = true;
        let p = propose(&result(AMD, 28.0, 35.7, ROOM, NATIVE), &a).unwrap();
        assert_eq!((to(&p, MODE), p.basis), (Some("quality"), Basis::Measured));
        // The small cut the mode made needless is taken back.
        let config = with(NATIVE, &[("water_quality", "ultra")]);
        let p = quality(&result(AMD, 28.0, 35.7, ROOM, &config), 30.0);
        assert!(set(&p, "water_quality").is_none() && set(&p, MODE).is_some(), "{p:?}");
    }

    #[test]
    fn ultra_performance_only_when_asked_for_and_only_when_it_reaches() {
        // From quality at 26.6: no lower by default; the note says what would reach it.
        let config = with(NATIVE, &[(MODE, "quality")]);
        let r = result(AMD, 26.6, 37.5, ROOM, &config);
        let p = quality(&r, 30.0);
        assert!(set(&p, MODE).is_none() && !p.reachable, "{p:?}");
        let further = p.notes.iter().find(|n| n.id == "further").expect("what would reach it");
        assert_eq!(further.args[..2], ["performance", "ultra performance"]);
        let p = propose(&r, &ask(30.0, Prefer::Balanced)).unwrap();
        assert_ne!(to(&p, MODE), Some("ultra performance"));
        let p = propose(&r, &ask(29.0, Prefer::Performance)).unwrap();
        assert_eq!((to(&p, MODE), set(&p, MODE).map(|c| c.effect)), (Some("ultra performance"), Some("mode_low")));
    }

    #[test]
    fn a_target_out_of_reach_is_not_every_cut() {
        for prefer in [Prefer::Quality, Prefer::Balanced, Prefer::Performance] {
            let p = propose(&result(AMD, 12.0, 83.0, ROOM, NATIVE), &ask(30.0, prefer)).unwrap();
            assert_eq!(to(&p, MODE), Some("quality"), "{p:?}");
            assert!(!p.reachable && noted(&p, "short") && !noted(&p, "further"), "{p:?}");
            assert!((15.0..16.0).contains(&p.predicted_fps), "{p:?}");
        }
    }

    #[test]
    fn a_run_the_processor_holds_is_left_alone() {
        let p = quality(&result(AMD, 25.0, 15.0, ROOM, &with(NATIVE, &[("global_illumination_quality", "ultra")])), 30.0);
        assert!(p.changes.is_empty() && !p.reachable, "{p:?}");
        assert_eq!((p.limit, p.predicted_fps), ("cpu", 25.0));
        assert!(noted(&p, "cpu"));
    }

    // --- A target already made ----------------------------------------------

    #[test]
    fn a_target_made_loses_nothing() {
        // 60 at the cap in quality, the card busy: native would be 49. 55 with the cap at default.
        for (fps, card, config) in [
            (60.0, 16.0, with(NATIVE, &[(MODE, "quality")])),
            (55.0, 18.0, vec![("upscaler", "fsr"), (MODE, "quality")]),
            (45.0, 22.0, with(NATIVE, &[("frame_generation", "2x"), ("global_illumination_quality", "ultra")])),
        ] {
            let p = quality(&result(AMD, fps, card, ROOM, &config), 30.0);
            assert!(p.changes.is_empty(), "{p:?}");
            assert!(p.reachable && noted(&p, "met"), "{p:?}");
            assert_eq!(p.predicted_fps, fps);
        }
    }

    #[test]
    fn idle_card_time_sharpens_the_picture_without_a_frame_lost() {
        let config = with(NATIVE, &[(MODE, "performance"), ("global_illumination_quality", "medium")]);
        let p = quality(&result(AMD, 60.0, 8.0, ROOM, &config), 30.0);
        assert_eq!(set(&p, MODE).map(|c| (c.to.as_str(), c.reason, c.effect)), Some(("native", "headroom", "mode_up")));
        // The room left in the card's memory is a judgement: said, and the change an estimate.
        assert_eq!((set(&p, MODE).unwrap().basis, p.basis), (Basis::Estimated, Basis::Estimated));
        assert!(p.notes.iter().any(|n| n.id == "vram_room" && n.args == ["90"]), "{p:?}");
        assert!(p.predicted_fps >= 60.0, "{p:?}");
        assert_eq!(p.changes.len(), 1, "no option of the title's goes up: {p:?}");
    }

    #[test]
    fn the_mode_never_goes_up_where_the_cards_memory_has_no_room() {
        let config = with(NATIVE, &[("upscaler", "dlss"), (MODE, "performance")]);
        // 8 GB: native asks some 2 GB more than performance.
        let p = quality(&result(RTX, 45.0, 11.0, (7000, 8000), &config), 30.0);
        assert!(p.changes.is_empty(), "{p:?}");
        // With no reading of the memory neither.
        let mut r = result(RTX, 60.0, 8.0, (0, 0), &config);
        assert!(quality(&r, 30.0).changes.is_empty());
        // Some room: only as far as it goes, at the output's own pixels.
        r = result(AMD, 60.0, 5.0, (12000, 15000), &with(&config, &[("upscaler", "fsr")]));
        assert_eq!(to(&quality(&r, 30.0), MODE), Some("ultra quality"));
        r.set("resolution", "3840x2160");
        assert!(quality(&r, 30.0).changes.is_empty());
        r = result(AMD, 60.0, 5.0, (12950, 15000), &with(&config, &[("upscaler", "fsr")]));
        assert!(quality(&r, 30.0).changes.is_empty(), "past 90% of the budget");
    }

    // --- The cap, the makers, frame generation ------------------------------

    #[test]
    fn a_run_at_its_cap_needs_only_the_cap_raised_where_the_card_has_time() {
        let r = result(AMD, 30.0, 12.0, ROOM, &with(NATIVE, &[("frame_rate", "30")]));
        let p = quality(&r, 60.0);
        assert_eq!((to(&p, "frame_rate"), p.changes.len()), (Some("60"), 1), "{p:?}");
        assert!(p.reachable && p.predicted_fps <= 60.0, "{p:?}");
        assert_eq!(p.basis, Basis::Estimated);
        // The cap left at default is the layer's 30.
        let p = quality(&result(AMD, 29.9, 12.0, ROOM, &[("upscaler", "fsr"), (MODE, "native")]), 60.0);
        assert_eq!(to(&p, "frame_rate"), Some("60"));
        // The cap is never lowered.
        for (fps, target) in [(100.0, 30.0), (25.0, 30.0)] {
            let p = quality(&result(AMD, fps, 1000.0 / fps, ROOM, &with(NATIVE, &[("frame_rate", "120")])), target);
            assert!(set(&p, "frame_rate").is_none(), "{p:?}");
        }
    }

    #[test]
    fn the_target_is_the_players_cap_unless_asked() {
        let target = |config: &[(&str, &str)], asked: Option<u32>| target_for(&result(AMD, 30.0, 12.0, ROOM, config), asked);
        // The cap left at default (or not in the result): the layer's 30.
        assert_eq!(DEFAULT_TARGET_FPS, 30);
        assert_eq!(target(&[("upscaler", "fsr")], None), 30.0);
        assert_eq!(target(&[("frame_rate", "default")], None), 30.0);
        // Raised: the player's value, each step the option has.
        for cap in CAPS {
            assert_eq!(target(&[("frame_rate", &cap.to_string())], None), f64::from(cap));
        }
        // A variable can say more than the command takes: aimed at as far as the range goes.
        assert_eq!(target(&[("frame_rate", "300")], None), 240.0);
        assert_eq!(target(&[("frame_rate", "5")], None), 10.0);
        // A word that is no number is no cap.
        assert_eq!(target(&[("frame_rate", "off")], None), 30.0);
        // A target asked for wins.
        assert_eq!(target(&[("frame_rate", "120")], Some(60)), 60.0);
        assert_eq!(target(&[], Some(45)), 45.0);
    }

    #[test]
    fn a_run_at_the_default_cap_made_its_target_and_one_at_a_raised_cap_aims_at_it() {
        // At default the cap is 30: a run at it made the target the cap gives, and loses nothing.
        let held = result(AMD, 29.9, 12.0, ROOM, &[("upscaler", "fsr"), (MODE, "quality")]);
        let p = quality(&held, target_for(&held, None));
        assert_eq!(p.target_fps, 30.0);
        assert!(p.reachable && noted(&p, "met") && set(&p, "frame_rate").is_none(), "{p:?}");
        assert!(p.changes.iter().all(|c| c.reason == "headroom"), "only a sharper picture, on card time left idle: {p:?}");
        // The player raised the cap to 60 and the run made 45, the card full: it aims at 60, and
        // the cap itself is not touched.
        let raised = result(AMD, 45.0, 22.0, ROOM, &with(NATIVE, &[(MODE, "quality"), ("global_illumination_quality", "ultra")]));
        let p = quality(&raised, target_for(&raised, None));
        assert_eq!(p.target_fps, 60.0);
        assert!(!p.changes.is_empty() && set(&p, "frame_rate").is_none(), "{p:?}");
    }

    #[test]
    fn nvidia_gets_dlss_on_an_rtx_only_and_never_fsr() {
        let config = with(NATIVE, &[(MODE, "native")]);
        let p = quality(&result(RTX, 27.0, 37.0, ROOM, &config), 30.0);
        assert_eq!(set(&p, "upscaler").map(|c| (c.to.as_str(), c.basis, c.reason)), Some(("dlss", Basis::Rule, "vendor")));
        for name in ["NVIDIA GeForce GTX 1080 Ti", "NVIDIA Quadro P4000", "NVIDIA TITAN V"] {
            for upscaler in ["default", "fsr", "off", "dlss"] {
                let p = quality(&result((name, "0x10de"), 25.0, 40.0, ROOM, &with(&config, &[("upscaler", upscaler)])), 30.0);
                assert!(set(&p, "upscaler").is_none() && set(&p, MODE).is_none(), "{name} {upscaler}: {p:?}");
                assert!(noted(&p, "no_upscaler"), "{p:?}");
            }
        }
        // DLSS's files not here.
        let mut a = ask(30.0, Prefer::Quality);
        a.upscalers = Some(vec!["fsr".into()]);
        let p = propose(&result(RTX, 27.0, 37.0, ROOM, &config), &a).unwrap();
        assert!(p.changes.iter().all(|c| c.to != "fsr" && c.to != "dlss"), "{p:?}");
        let quadro = result(("NVIDIA Quadro RTX 4000", "0x10de"), 27.0, 37.0, ROOM, &config);
        assert_eq!(to(&quality(&quadro, 30.0), "upscaler"), Some("dlss"));
    }

    #[test]
    fn amd_and_intel_get_fsr_and_never_dlss() {
        for card in [AMD, ("Intel(R) Arc(TM) B580 Graphics", "0x8086")] {
            let p = quality(&result(card, 27.0, 37.0, ROOM, &with(NATIVE, &[("upscaler", "dlss")])), 30.0);
            assert_eq!(to(&p, "upscaler"), Some("fsr"), "{p:?}");
            // The title's own at two thirds: a lower mode turns FSR on.
            let r = result(card, 29.0, 34.4, ROOM, &with(NATIVE, &[("upscaler", "off")]));
            let p = propose(&r, &ask(29.4, Prefer::Balanced)).unwrap();
            assert_eq!((to(&p, "upscaler"), to(&p, MODE)), (Some("fsr"), Some("performance")), "{p:?}");
        }
    }

    #[test]
    fn frame_generation_is_never_turned_on_to_reach_the_target() {
        for prefer in [Prefer::Quality, Prefer::Balanced, Prefer::Performance] {
            let r = result(AMD, 12.0, 83.0, ROOM, &with(NATIVE, &[("frame_generation", "off")]));
            let p = propose(&r, &ask(DEFAULT_TARGET_FPS.into(), prefer)).unwrap();
            assert!(!p.reachable);
            assert!(set(&p, "frame_generation").is_none() && set(&p, "frame_generator").is_none(), "{p:?}");
        }
    }

    #[test]
    fn frame_generation_on_is_proposed_off_and_its_card_time_not_counted() {
        let config = with(NATIVE, &[("frame_generation", "2x"), ("frame_generator", "fsr")]);
        let (r, without) = (result(AMD, 27.0, 37.0, ROOM, &config), result(AMD, 27.0, 37.0, ROOM, NATIVE));
        let (p, q) = (quality(&r, 30.0), quality(&without, 30.0));
        assert_eq!(set(&p, "frame_generation").map(|c| (c.from.as_str(), c.to.as_str(), c.reason)), Some(("2x", "off", "fg")));
        assert!(noted(&p, "fg_not_counted") && !noted(&q, "fg_not_counted"));
        assert_eq!(p.predicted_fps, q.predicted_fps);
        assert_eq!(p.changes[1..], q.changes[..]);
    }

    // --- What is said -------------------------------------------------------

    #[test]
    fn measured_is_said_only_of_the_card_and_size_measured() {
        let mut a = ask(30.0, Prefer::Quality);
        a.measured_only = true;
        let p = propose(&result(AMD, 27.0, 37.0, ROOM, NATIVE), &a).unwrap();
        assert_eq!((p.basis, set(&p, MODE).unwrap().basis), (Basis::Measured, Basis::Measured));
        assert!(noted(&p, "costs_same"));
        let intel = ("Intel(R) Arc(TM) B580 Graphics", "0x8086");
        for (card, size) in [(intel, "2560x1440"), (AMD, "3840x2160"), (AMD, "default")] {
            let p = propose(&result(card, 27.0, 37.0, ROOM, &with(NATIVE, &[("resolution", size)])), &a).unwrap();
            assert_eq!((p.basis, set(&p, MODE).unwrap().basis), (Basis::Estimated, Basis::Estimated), "{p:?}");
            assert!(noted(&p, "costs_other"));
        }
    }

    #[test]
    fn every_change_says_what_the_picture_loses_and_every_note_has_its_words() {
        let effects = ["mode_up", "mode_down", "mode_low", "upscaler", "cap", "fg"].into_iter().chain(CUTS.iter().map(|c| c.effect));
        for id in effects {
            assert!(clancy_core::i18n::lookup(&format!("autoconfig.effect.{id}")).is_some(), "{id}");
        }
        for id in [
            "costs_same", "costs_other", "no_card_time", "met", "no_upscaler", "cpu", "short", "further", "close", "fg_not_counted",
            "cpu_unknown", "vram_full", "variable", "vram_room",
        ] {
            assert!(clancy_core::i18n::lookup(&format!("autoconfig.note.{id}")).is_some(), "{id}");
        }
        let mut r = result(AMD, 27.0, 37.0, ROOM, NATIVE);
        r.set("by_variable", "upscaler_mode=CLANCY_UPSCALER_SCALE,frame_rate=CLANCY_FRAME_RATE");
        let p = quality(&r, 30.0);
        assert_eq!(p.notes.iter().filter(|n| n.id == "variable").count(), 1, "only of what changes: {p:?}");
        let text = text(&p);
        assert!(text.starts_with("autoconfig\t1\ntarget_fps\t30\nmeasured_fps\t27.0\n"), "{text}");
        for line in text.lines() {
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["set", _, _, _, _, _, effect] => assert!(effect.len() > 10 && !effect.starts_with("autoconfig."), "{line}"),
                ["note", id, said] => assert!(said.len() > 10 && !said.starts_with("autoconfig.") && !id.contains(' '), "{line}"),
                [_, _] => {}
                _ => panic!("{line}"),
            }
        }
        assert!(text.contains("RX 7800 XT") && text.contains("CLANCY_UPSCALER_SCALE"), "{text}");
    }

    #[test]
    fn a_run_that_did_not_finish_or_makes_no_sense_is_refused() {
        let mut r = result(AMD, 60.0, 10.0, ROOM, &[]);
        assert!(propose(&r, &ask(0.0, Prefer::Quality)).is_err());
        r.set("fps_avg", "1e300");
        assert!(propose(&r, &ask(30.0, Prefer::Quality)).is_err());
        r.set("status", "no_world");
        assert!(propose(&r, &ask(60.0, Prefer::Quality)).unwrap_err().contains("did not finish"));
    }

    #[test]
    fn the_modes_costs_come_from_the_table() {
        let (q, memory, b) = mode_cost(3).unwrap();
        assert!((q - 0.786).abs() < 1e-9 && memory == -1242.0 && b == Basis::Measured);
        let (uq, memory, b) = mode_cost(4).unwrap();
        assert!(uq > q && uq < 1.0 && (-1242.0..0.0).contains(&memory) && b == Basis::Estimated);
        assert_eq!(vendor_of("0x10de"), Vendor::Nvidia);
        assert_eq!(vendor_of("8086"), Vendor::Intel);
        assert_eq!(vendor_of(""), Vendor::Other);
    }
}
