//! The Performance page's benchmark: the run (from the default scene or the player's save), its
//! figures and its code to share, and the automatic configuration's proposal, applied when the
//! player asks ([`crate::bench`]).

use super::*;
use std::sync::atomic::AtomicBool;

/// The frame rate the automatic configuration aims at: the player's cap (Graphics), 30 by default (2.0).
pub(super) fn bench_target(s: &Settings) -> u32 {
    play::frame_rate(s.get("frame_rate"))
}

/// The benchmark's state: a run under way, and the last one's outcome.
#[derive(Default)]
pub(super) struct BenchView {
    run: Option<BenchRun>,
    last: Option<bench::Outcome>,
    /// The last proposal was applied.
    applied: bool,
}

struct BenchRun {
    rx: Receiver<bench::Outcome>,
    stop: Arc<AtomicBool>,
    progress: Progress,
    began: std::time::Instant,
}

impl App {
    /// Whether a benchmark runs (its game is this launcher's, and nothing else may start).
    pub(super) fn benchmarking(&self) -> bool {
        self.bench.run.is_some()
    }

    /// The run's outcome taken when it comes (from `poll`, on any page).
    pub(super) fn poll_bench(&mut self) {
        let Some(run) = &self.bench.run else { return };
        let outcome = match run.rx.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => bench::Outcome::Failed("the benchmark's thread ended without an answer".to_owned()),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
        };
        self.bench.run = None;
        self.bench.last = Some(outcome);
        self.bench.applied = false;
    }

    /// The benchmark's group of the Performance page, where this folder's `clancy.exe` has it.
    pub(super) fn bench_group(&mut self, ui: &mut egui::Ui) {
        if !self.has_cap(caps::BENCHMARK) {
            return;
        }
        head(ui, self.t("grp_bench"), true);
        self.foot(ui, "bench_intro");
        let running = self.bench.run.is_some();
        if self.has_cap_at(caps::BENCHMARK, 2) {
            self.picker_card(ui, "bench_scene", "bench_scene", "bench_scene_note", !running);
        }
        // The target is the player's cap (Graphics; 30 by default, 2.0), not a choice of its own.
        if self.has_cap(caps::AUTOCONFIG) {
            let target = format!("{} FPS", bench_target(&self.s));
            card(ui, self.t("bench_target"), self.t("bench_target_note"), !running, |ui| {
                ui.label(RichText::new(target).font(body()));
            });
        }
        // Off while a game, a preparation or a download runs, and without the game's folder.
        let why = if running {
            None
        } else if !self.running.1.is_empty() {
            Some(self.t("why_bench_game"))
        } else if self.preparing.is_some() || self.task.is_some() {
            Some(self.t("why_busy"))
        } else if paths::title_id(self.s.get("game_dir")).is_none() {
            Some(self.t("why_bench_no_game"))
        } else {
            None
        };
        let bw = self.buttons_w(ui, &["b_bench", "b_bench_stop"]);
        let mut act = None;
        card_help(ui, self.t("t_bench"), self.help_of("t_bench_note", None), why.map(|text| Why { text, fix: None }), |ui| {
            if running {
                if button(ui, self.t("b_bench_stop"), false, bw, 32.0).clicked() {
                    act = Some(false);
                }
            } else if button(ui, self.t("b_bench"), true, bw, 32.0).clicked() {
                act = Some(true);
            }
        });
        match act {
            Some(true) => self.start_bench(),
            Some(false) => {
                if let Some(run) = &self.bench.run {
                    run.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            None => {}
        }
        if let Some(run) = &self.bench.run {
            let said = run.progress.lock().map(|p| p.clone()).unwrap_or_default();
            let line = fmt(self.t("bench_running"), &[&clock(run.began.elapsed())]);
            banner(ui, &if said.is_empty() { line } else { format!("{line}\n{said}") }, false);
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
        self.bench_outcome(ui);
    }

    /// A run started on a thread of its own, with what the page chose.
    fn start_bench(&mut self) {
        let Some(layer) = self.root.layer.clone() else { return };
        let gate = self.int8_gate(&layer);
        let scene = self.has_cap_at(caps::BENCHMARK, 2) && self.s.get("bench_scene") == "default";
        let autoconfig = self.has_cap(caps::AUTOCONFIG).then(|| {
            let l = Some(&layer);
            let ups = bench::upscalers_here(self.has_nvidia, play::dlss_answers(l, self.has_nvidia), play::has_fsr(l));
            (bench_target(&self.s).to_string(), self.lang.code().to_owned(), ups)
        });
        let progress: Progress = Arc::new(Mutex::new(String::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let job = bench::Job { s: self.s.clone(), layer, gate, scene, autoconfig, progress: progress.clone(), stop: stop.clone() };
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(bench::run(&job));
        });
        self.bench = BenchView { run: Some(BenchRun { rx, stop, progress, began: std::time::Instant::now() }), last: None, applied: false };
    }

    /// What the last run ended with.
    fn bench_outcome(&mut self, ui: &mut egui::Ui) {
        let Some(outcome) = self.bench.last.clone() else { return };
        match outcome {
            bench::Outcome::Stopped => banner(ui, self.t("bench_stopped"), false),
            bench::Outcome::SceneNotYet => banner(ui, self.t("bench_scene_not_yet"), true),
            bench::Outcome::Refused { code, why } => {
                let text = match code.as_str() {
                    "game_running" => self.t("bench_game_running").to_owned(),
                    "no_space" => self.t("bench_no_space").to_owned(),
                    _ => fmt(self.t("bench_failed"), &[if why.is_empty() { &code } else { &why }]),
                };
                banner(ui, &text, true);
            }
            bench::Outcome::Failed(e) => banner(ui, &fmt(self.t("bench_failed"), &[&e]), true),
            bench::Outcome::Done { result, file, proposal, scene } => {
                if !result.ok() {
                    banner(ui, &fmt(self.t("bench_not_measured"), &[result.get("status").unwrap_or("?")]), true);
                } else {
                    self.bench_figures(ui, &result, scene);
                }
                if let Some(file) = &file
                    && button(ui, self.t("b_bench_files"), false, 0.0, 30.0).clicked()
                {
                    paths::show_in_folder(file);
                }
                match proposal {
                    Some(Ok(p)) => self.bench_proposal(ui, &p, result.get("config.upscaler")),
                    Some(Err(e)) => banner(ui, &fmt(self.t("auto_failed"), &[&e]), true),
                    None => {}
                }
            }
        }
    }

    /// A measured run's figures, what it ran with, and its code to share.
    fn bench_figures(&mut self, ui: &mut egui::Ui, result: &bench::BenchResult, scene: bool) {
        let dash = || "–".to_owned();
        let [avg, low, p99, card] = bench::figures(result).map(|v| v.map_or_else(dash, |x| self.num(x)));
        let ran = bench::ran_with(result);
        let upscaler = match (ran.get("config.upscaler"), ran.get("config.upscaler_mode")) {
            (Some(&by), Some(&mode)) if by != "off" => format!("{} {mode}", by.to_uppercase()),
            _ => self.t("v_game_taa").to_owned(),
        };
        // The default scene measured with the player's own graphics options (`scene_options player`).
        let mut place = self.t(if scene { "v_scene_default" } else { "v_scene_save" }).to_owned();
        if result.get("scene_options") == Some("player") {
            place = format!("{place} ({})", self.t("bench_scene_player"));
        }
        let with = [ran.get("resolution").copied().unwrap_or("?"), &upscaler, &place].join(" · ");
        banner(ui, &format!("{}\n{with}", fmt(self.t("bench_figures"), &[&avg, &low, &p99, &card])), false);
        if let Some(code) = result.get("share_code") {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(self.t("bench_code")).color(c::SUB));
                ui.add(egui::Label::new(RichText::new(code).monospace()).truncate());
                if button(ui, self.t("b_copy"), false, 0.0, 28.0).clicked() {
                    ui.ctx().copy_text(code.to_owned());
                }
            });
            ui.add_space(4.0);
        }
    }

    /// The automatic configuration's proposal: each change with what it does to the picture (an
    /// estimate where it was not measured on a card like this), its notes, and Apply.
    fn bench_proposal(&mut self, ui: &mut egui::Ui, p: &bench::Proposal, ran: Option<&str>) {
        ui.add_space(6.0);
        ui.label(RichText::new(fmt(self.t("auto_title"), &[&p.target_fps])).strong());
        let summary = if p.sets.is_empty() {
            self.t("auto_nothing").to_owned()
        } else if p.reachable {
            fmt(self.t("auto_reach"), &[&self.num(&p.predicted_fps), &self.num(&p.measured_fps)])
        } else {
            fmt(self.t("auto_short"), &[&self.num(&p.predicted_fps), &self.num(&p.measured_fps)])
        };
        ui.label(summary);
        for set in &p.sets {
            let (name, old, new) = self.option_words(&set.key, &set.old, &set.new);
            let estimate = if set.estimated { format!(" ({})", self.t("auto_estimate")) } else { String::new() };
            ui.label(format!("• {name}: {old} → {new}. {}{estimate}", set.effect));
        }
        for (_, text) in &p.notes {
            ui.label(RichText::new(text).font(desc()).color(c::SUB));
        }
        if p.sets.is_empty() {
            return;
        }
        ui.add_space(4.0);
        if self.bench.applied {
            ui.label(RichText::new(self.t("auto_applied")).color(c::SUB));
        } else if button(ui, self.t("b_apply"), true, 0.0, 32.0).clicked() {
            self.apply_proposal(p, ran);
        }
    }

    /// An option's name and two of its values as the pages show them: the catalogue's words where
    /// it has the option, else the key and the values as they are.
    fn option_words(&self, key: &str, old: &str, new: &str) -> (String, String, String) {
        match key {
            "upscaler" | "upscaler_mode" => return (self.t("upscaler").to_owned(), old.to_owned(), new.to_owned()),
            "frame_rate" => return (self.t("rate").to_owned(), old.to_owned(), new.to_owned()),
            "frame_generation" => return (self.t("framegen").to_owned(), old.to_owned(), new.to_owned()),
            _ => {}
        }
        let opt = match &self.opts.cat {
            Some((_, Some(cat))) => cat.tabs.iter().flat_map(|t| &t.sections).flat_map(|s| &s.opts).find(|o| o.key == key).cloned(),
            _ => None,
        };
        match opt {
            Some(o) => {
                let word = |v: &str| o.values.iter().find(|(k, _)| k.eq_ignore_ascii_case(v)).map_or_else(|| v.to_owned(), |(_, w)| w.clone());
                (o.name.clone(), word(old), word(new))
            }
            None => (key.to_owned(), old.to_owned(), new.to_owned()),
        }
    }

    /// The proposal kept: the launcher's own choices in its settings (written to the game at the
    /// next PLAY), the others into the game's `settings.ini` now.
    fn apply_proposal(&mut self, p: &bench::Proposal, ran: Option<&str>) {
        let (ours, game) = bench::apply(&p.sets, &self.s, ran, self.has_nvidia);
        for (k, v) in ours {
            self.s.set(k, v);
        }
        if !game.is_empty()
            && let Some(layer) = &self.root.layer
            && let Some(files) = options::Files::of(layer, self.s.get("game_dir"))
        {
            let values: Vec<(&str, String)> = game.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            if let Err(e) = options::set_values(&files.settings, &values) {
                self.say(fmt(self.t("auto_not_written"), &[&files.settings.display().to_string(), &e.to_string()]), Kind::Warning);
                return;
            }
            // The game options read again from their file.
            self.opts.read = None;
        }
        self.bench.applied = true;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::folder;
    use super::*;

    /// Each outcome of a run is drawn on the Performance page (its figures, its code, the proposal
    /// and Apply), and Apply keeps the launcher's choices and writes the game's.
    #[test]
    fn every_outcome_is_drawn_and_a_proposal_applied() {
        let (dir, mut app) = folder("bench-outcomes");
        app.opts.cat = Some((Lang::En, None));
        app.caps = Some(caps::Caps::parse("benchmark\t2\nautoconfig\t1\n"));
        app.page = PERFORMANCE;
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        let draw = |app: &mut App| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(940.0, 720.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.draw_page(ui));
            out.textures_delta.clear();
        };
        let result = match bench::read_printed("format\tclancy-benchmark\nversion\t1\nstatus\tok\nfps_avg\t47.3\nfps_p1_low\t31\nframe_ms_p99\t29.8\ncard_ms_avg\t17.2\nresolution\t2560x1440\nconfig.upscaler\tfsr\nconfig.upscaler_mode\tquality\nscene_options\tplayer\nshare_code\tCLB1-abc\n") {
            Some(bench::Printed::Result(r, _)) => r,
            other => panic!("{other:?}"),
        };
        let set = |key: &str, new: &str, old: &str| bench::Set { key: key.into(), new: new.into(), old: old.into(), estimated: true, effect: "Softer.".into() };
        let proposal = bench::Proposal {
            target_fps: "60".into(),
            measured_fps: "47.3".into(),
            predicted_fps: "58".into(),
            reachable: false,
            sets: vec![set("shadow_quality", "high", "ultra"), set("upscaler_mode", "balanced", "quality")],
            notes: vec![("short".into(), "It gets to 58.".into())],
        };
        let outcomes = [
            bench::Outcome::Stopped,
            bench::Outcome::SceneNotYet,
            bench::Outcome::Refused { code: "game_running".into(), why: String::new() },
            bench::Outcome::Refused { code: "other".into(), why: "why".into() },
            bench::Outcome::Failed("no".into()),
            bench::Outcome::Done { result: bench::BenchResult { lines: vec![("status".into(), "stalled".into())] }, file: None, proposal: None, scene: false },
            bench::Outcome::Done { result: result.clone(), file: Some(dir.join("b.txt")), proposal: Some(Err("x".into())), scene: true },
            bench::Outcome::Done { result, file: None, proposal: Some(Ok(proposal.clone())), scene: true },
        ];
        for outcome in outcomes {
            app.bench.last = Some(outcome);
            draw(&mut app);
        }
        app.s.set("upscaler", "fsr quality");
        app.apply_proposal(&proposal, Some("fsr"));
        assert!(app.bench.applied);
        assert_eq!(app.s.get("upscaler"), "fsr balanced");
        let files = options::Files::of(app.root.layer.as_ref().unwrap(), app.s.get("game_dir"));
        if let Some(files) = files {
            assert!(options::read_text(&files.settings).contains("shadow_quality = high"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
