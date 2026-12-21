//! The Support page: the last crash, the logs, what the PC is checked for, and what a player changes
//! when told to (the audio's memory, variables).

use super::*;

impl App {
    pub(super) fn page_support(&mut self, ui: &mut egui::Ui) {
        let bw = self.buttons_w(ui, &["b_report", "b_open", "b_zip", "b_tdr_raise", "b_tdr_reset"]);
        let crashed = self.crash_card(ui, bw);
        self.files_group(ui, bw, !crashed);
        head(ui, self.t("grp_audio"), false);
        self.picker_card(ui, "audio_lock", "audio_lock", "audio_lock_note", true);
        head(ui, self.t("grp_extra"), false);
        // A standing word, not a state: under the heading as a note (D3).
        self.foot(ui, "adv_show_note");
        let mut extra = self.s.get("extra").to_owned();
        let more = egui::Frame::new().fill(c::CARD).corner_radius(CornerRadius::ZERO).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(self.t("extra_title")).font(title_font()));
            ui.add(egui::Label::new(RichText::new(self.t("extra")).font(desc()).color(c::SUB)).wrap());
            ui.add_space(6.0);
            ui.add_sized(vec2(ui.available_width(), 32.0), egui::TextEdit::singleline(&mut extra).font(body()).align(Align2::LEFT_CENTER).margin(vec2(10.0, 6.0)));
        });
        seek(ui, self.t("extra_title"), more.response.rect, false);
        self.s.set("extra", extra.trim());
    }

    /// The game's last crash, with what to try for its kind and the report; whether there is one.
    fn crash_card(&mut self, ui: &mut egui::Ui, bw: f32) -> bool {
        let layer = self.root.layer.clone();
        if self.last_crash.as_ref().is_none_or(|(read, _)| read.elapsed() >= std::time::Duration::from_secs(3)) {
            self.last_crash = Some((std::time::Instant::now(), services::last_crash(layer.as_ref())));
        }
        let crash = self.last_crash.as_ref().and_then(|(_, crash)| crash.clone());
        let Some(crash) = crash else { return false };
        head(ui, self.t("grp_crash"), true);
        let when = paths::local_time(crash.when);
        let mut what = crash.what.clone();
        if what.chars().count() > 160 {
            what = what.chars().take(160).collect::<String>() + "...";
        }
        let note = format!("{when}: {what}\n\n{}", self.t(services::crash_hint(&crash.what)));
        let mut report = false;
        card(ui, self.t("t_last_crash"), &note, true, |ui| {
            report = button(ui, self.t("b_report"), false, bw, 32.0).clicked();
        });
        if report {
            // What the log holds at the click, not what the page showed a moment ago.
            let crash = services::last_crash(layer.as_ref()).unwrap_or(crash);
            let when = paths::local_time(crash.when);
            self.report(&crash, &when);
        }
        true
    }

    /// The logs, the memory check before PLAY and Windows' GPU timeout.
    fn files_group(&mut self, ui: &mut egui::Ui, bw: f32, first: bool) {
        head(ui, self.t("grp_files"), first);
        let mut act = "";
        card(ui, self.t("t_logs"), self.t("t_logs_note"), true, |ui| {
            if button(ui, self.t("b_open"), false, bw, 32.0).clicked() {
                act = "logs";
            }
        });
        card(ui, self.t("t_zip"), self.t("t_zip_note"), true, |ui| {
            if button(ui, self.t("b_zip"), false, bw, 32.0).clicked() {
                act = "zip";
            }
        });
        self.toggle_card(ui, "memory_check", "mem_check", "mem_check_note", true);
        self.tdr_card(ui, bw);
        if act.is_empty() {
            return;
        }
        let Some(layer) = self.root.layer.clone() else {
            self.say(self.t("m_no_layer"), Kind::Warning);
            return;
        };
        if act == "logs" {
            let d = layer.home.join("logs");
            let _ = std::fs::create_dir_all(&d);
            paths::open(&d.display().to_string());
        } else if services::log_zip(&layer).is_none() {
            self.say(self.t("m_no_zip"), Kind::Warning);
        }
    }

    /// Windows' GPU timeout: how long a card may take before Windows resets it (the run then
    /// ends with a device removal), read from the registry; raised to 10 s, or back to Windows'
    /// own, by `clancy.exe tdr` run as Administrator.
    pub(super) fn tdr_card(&mut self, ui: &mut egui::Ui, bw: f32) {
        let now = *self.tdr.0.get_or_insert_with(paths::tdr_delay);
        let note = fmt(self.t("t_tdr_note"), &[&now.unwrap_or(2).to_string()]);
        let busy = self.tdr.1.is_some();
        let mut run: Option<&'static str> = None;
        card_help(ui, self.t("t_tdr"), Help { note: &note, more: self.more_of("t_tdr_note"), link: None }, None, |ui| {
            ui.add_enabled_ui(!busy && now.is_none_or(|s| s < 10), |ui| {
                if button(ui, self.t("b_tdr_raise"), false, bw, 32.0).clicked() {
                    run = Some("tdr --delay 10");
                }
            });
            if now.is_some() {
                ui.add_enabled_ui(!busy, |ui| {
                    if button(ui, self.t("b_tdr_reset"), false, bw, 32.0).clicked() {
                        run = Some("tdr --reset");
                    }
                });
            }
        });
        if let (Some(args), Some(layer)) = (run, &self.root.layer) {
            let exe = layer.exe.clone();
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(paths::run_elevated(&exe, args));
            });
            self.tdr.1 = Some(rx);
        } else if run.is_some() {
            self.say(self.t("m_no_layer"), Kind::Warning);
        }
    }
}
