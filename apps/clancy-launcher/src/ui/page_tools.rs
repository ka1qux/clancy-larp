//! The Tools page.

use super::*;

impl App {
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

    /// Support's top: the version installed, what the last look for a newer one found and when,
    /// and the button to look now (with a new one found, its notes and its update), then the test
    /// channel's switch. It shows the state and the action; Home keeps its own card for a new
    /// version, and the red dot of the side bar leads there.
    pub(super) fn update_section(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("t_update"), true);
        let title = self.t("upd_installed");
        let version = format!("v{}", self.root.version);
        // What the last look found, in the colour of its weight; a new one's words are bold.
        let (state, ink) = match &self.check {
            Check::Idle => (self.t("upd_idle").to_owned(), c::SUB),
            Check::Checking { .. } => (self.t("upd_checking").to_owned(), c::SUB),
            Check::Latest => (self.t("upd_latest").to_owned(), c::GOOD),
            Check::New(r) if r.is_test() => (format!("{} ({})", fmt(self.t("home_upd"), &[&r.version_text()]), self.t("upd_tests")), c::ACCENT_TEXT),
            Check::New(r) => (fmt(self.t("home_upd"), &[&r.version_text()]), c::ACCENT_TEXT),
            Check::Failed(e) => (fmt(self.t("upd_failed"), &[e]), c::WARN),
            Check::Dev => (self.t("upd_dev").to_owned(), c::SUB),
        };
        // When the last look that got an answer was: said with what it found, not with a failure
        // (which got none), nor while a look is under way, nor in a source tree.
        let ago = match (&self.check, self.looked) {
            (Check::Latest | Check::New(_), Some(at)) => {
                let (key, n) = ago_words(at.elapsed());
                Some(fmt(self.t(key), &[&n.to_string()]))
            }
            _ => None,
        };
        // A new version's buttons stay while a look for a still newer one is under way.
        let new = self.check.release().map(|r| (fmt(self.t("b_update"), &[&r.version_text()]), r.notes_url()));
        let can = !matches!(self.check, Check::Dev | Check::Checking { .. }) && self.task.is_none();
        let (mut check, mut update, mut notes) = (false, false, false);
        // The other versions (a list under the card) and the one of before, when there is one.
        let prev = self.prev_version();
        let ready = self.root.packaged && self.task.is_none() && self.running.1.is_empty();
        let (mut others, mut back): (Option<egui::Response>, Option<egui::Response>) = (None, None);
        let frame = egui::Frame::new().fill(c::CARD).stroke(Stroke::new(1.0, c::CARD_LINE)).corner_radius(CornerRadius::same(R_LG)).inner_margin(egui::Margin::symmetric(SP_LG as i8, SP_MD as i8));
        let card = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Sides::new().shrink_left().spacing(SP_XL).show(
                ui,
                |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = SP_XS;
                        // Lines of their own height (a row is a control's, CTL_H, at the least).
                        ui.spacing_mut().interact_size.y = 0.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = SP_SM;
                            ui.label(RichText::new(title).font(desc()).color(c::SUB));
                            ui.label(RichText::new(&version).font(cond(18.0)).color(c::TEXT));
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = SP_MD;
                            let font = if matches!(self.check, Check::New(_)) { strong() } else { desc() };
                            ui.add(egui::Label::new(RichText::new(&state).font(font).color(ink)).wrap());
                            if let Some(ago) = &ago {
                                ui.add(egui::Label::new(RichText::new(ago).font(desc()).color(c::SUB)).wrap());
                            }
                        });
                    });
                },
                |ui| {
                    check = ui.add_enabled_ui(can, |ui| button(ui, self.t("b_check"), false, 120.0, CTL_H)).inner.clicked();
                },
            );
            // A new version: what to do about it, under the words.
            if let Some((label, _)) = &new {
                ui.add_space(SP_MD);
                // Wrapping: in a narrow window, or a language with long words, the second button goes under.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = SP_SM;
                    update = ui.add_enabled_ui(self.task.is_none(), |ui| button(ui, label, true, 120.0, CTL_H)).inner.on_hover_text(self.t("home_upd_note")).clicked();
                    notes = button(ui, self.t("b_notes"), false, 120.0, CTL_H).clicked();
                });
            }
            ui.add_space(SP_SM);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = SP_SM;
                let label = self.t(if self.versions.open { "b_versions_hide" } else { "b_versions" });
                others = Some(ui.add_enabled_ui(self.root.packaged, |ui| button(ui, label, false, 120.0, CTL_H_SM)).inner.on_hover_text(self.t("upd_versions_note")));
                if let Some(v) = &prev {
                    back = Some(ui.add_enabled_ui(ready, |ui| button(ui, &fmt(self.t("b_back_to"), &[v]), false, 120.0, CTL_H_SM)).inner.on_hover_text(self.t("upd_back_note")));
                }
            });
        });
        seek(ui, title, card.response.rect, false);
        if let Some(r) = &others {
            seek(ui, self.t("upd_versions"), r.rect, false);
        }
        if let Some(r) = &back {
            seek(ui, self.t("upd_back"), r.rect, false);
        }
        if others.is_some_and(|r| r.clicked()) {
            self.versions.open = !self.versions.open;
        }
        if back.is_some_and(|r| r.clicked())
            && let Some(v) = prev
        {
            self.back_to(v);
        }
        if self.versions.open {
            self.versions_panel(ui);
        }
        ui.add_space(SP_XS);
        // The test channel: test builds (pre-releases) offered as updates too; a look again when
        // it changes.
        let tests_were = self.s.on("update_tests");
        self.toggle_card(ui, "update_tests", "upd_tests", "upd_tests_note", true);
        if (tests_were != self.s.on("update_tests") && self.task.is_none() && !matches!(self.check, Check::Dev)) || check {
            self.start_check(true);
        }
        if update {
            self.on_update();
        }
        if notes && let Some((_, url)) = &new {
            paths::open(url);
        }
    }

    /// Support's "Other versions", under the version card: the published versions, newest first,
    /// each with its day, "test" for a test build and the one installed marked, and what it offers
    /// (the update, going back to it, installing it again). Test builds show with the test channel
    /// on. The list is read when it opens and kept ten minutes (GitHub's API allows few reads).
    pub(super) fn versions_panel(&mut self, ui: &mut egui::Ui) {
        // Read when it opens, and again once older than its time; not again by itself after a failure.
        if self.versions.error.is_none() {
            self.load_versions();
        }
        let ready = self.root.packaged && self.task.is_none() && self.running.1.is_empty();
        let rows = self.versions.list.as_ref().map(|(_, list)| update::shown(list, &self.root.version, self.s.on("update_tests")));
        let (mut pick, mut retry) = (None, false);
        ui.add_space(SP_XS);
        let frame = egui::Frame::new().fill(c::CARD).stroke(Stroke::new(1.0, c::CARD_LINE)).corner_radius(CornerRadius::same(R_LG)).inner_margin(egui::Margin::symmetric(SP_LG as i8, SP_MD as i8));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = SP_XS;
            ui.label(RichText::new(self.t("upd_versions")).font(title_font()).color(c::TEXT));
            ui.add(egui::Label::new(RichText::new(self.t("upd_versions_note")).font(desc()).color(c::SUB)).wrap());
            ui.add_space(SP_SM);
            let line = |ui: &mut egui::Ui, s: &str, ink: Color32| {
                ui.add(egui::Label::new(RichText::new(s).font(desc()).color(ink)).wrap());
            };
            match (&rows, &self.versions.error) {
                (None, Some(e)) => {
                    line(ui, &fmt(self.t("upd_list_failed"), &[e]), c::WARN);
                    retry = button(ui, self.t("b_retry"), false, 120.0, CTL_H_SM).clicked();
                }
                (None, None) if !self.root.packaged => line(ui, self.t("upd_dev"), c::SUB),
                (None, None) => line(ui, self.t("upd_list_loading"), c::SUB),
                (Some(rows), _) if rows.is_empty() => line(ui, self.t("upd_list_empty"), c::SUB),
                (Some(rows), error) => {
                    // A list kept while a new read failed: the failure said, and the button to try again.
                    if let Some(e) = error {
                        line(ui, &fmt(self.t("upd_list_failed"), &[e]), c::WARN);
                        retry = button(ui, self.t("b_retry"), false, 120.0, CTL_H_SM).clicked();
                        ui.add_space(SP_XS);
                    }
                    // A compact list that scrolls past a few rows; Tab goes through its buttons.
                    egui::ScrollArea::vertical().id_salt("versions").max_height(5.0 * (CTL_H + SP_SM)).auto_shrink([false, true]).show(ui, |ui| {
                        for (n, (l, act)) in rows.iter().enumerate() {
                            if n > 0 {
                                let x = ui.max_rect().x_range();
                                let y = ui.cursor().top();
                                ui.painter().hline(x, y, Stroke::new(1.0, c::LINE));
                                ui.add_space(1.0);
                            }
                            // The button's words, and what a screen reader says of it (with the version).
                            let (key, primary, spoken) = match act {
                                update::Act::Update => ("b_ver_update", true, "b_update"),
                                update::Act::Back => ("b_ver_back", false, "b_back_to"),
                                update::Act::Reinstall => ("b_ver_reinstall", false, "b_ver_reinstall_v"),
                            };
                            let spoken = fmt(self.t(spoken), &[&l.release.version_text()]);
                            let version = format!("v{}", l.release.version_text());
                            #[cfg(test)]
                            ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Vec<(String, &'static str)>>(versions_drawn_id()).push((version.clone(), key)));
                            egui::Sides::new().shrink_left().spacing(SP_MD).show(
                                ui,
                                |ui| {
                                    ui.set_min_height(CTL_H);
                                    ui.spacing_mut().item_spacing.x = SP_SM;
                                    ui.label(RichText::new(&version).font(strong()).color(c::TEXT));
                                    if !l.date.is_empty() {
                                        ui.label(RichText::new(&l.date).font(desc()).color(c::SUB));
                                    }
                                    if l.release.is_test() {
                                        ui.label(RichText::new(self.t("upd_tag_test")).font(small()).color(c::WARN));
                                    }
                                    if *act == update::Act::Reinstall {
                                        ui.label(RichText::new(self.t("upd_tag_installed")).font(small()).color(c::GOOD));
                                    }
                                },
                                |ui| {
                                    let r = ui.add_enabled_ui(ready, |ui| button(ui, self.t(key), primary, 110.0, CTL_H_SM)).inner;
                                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ready, &spoken));
                                    if r.clicked() {
                                        pick = Some(l.clone());
                                    }
                                },
                            );
                        }
                    });
                }
            }
        });
        if retry {
            self.versions.error = None;
            self.load_versions();
        }
        if let Some(l) = pick {
            self.ask_version(&l);
        }
    }

    pub(super) fn page_tools(&mut self, ui: &mut egui::Ui) {
        let keys = ["b_open", "b_zip", "b_clear", "b_clear_old", "b_report", "b_reset", "b_import", "b_set_export", "b_set_import", "b_tdr_raise", "b_tdr_reset", "b_donate", "donate_kofi", "b_pix_copy"];
        let bw = keys.iter().map(|k| ui.fonts_mut(|f| f.layout_no_wrap(self.t(k).to_owned(), body(), c::TEXT).size().x) + 36.0).fold(120.0, f32::max);
        let layer = self.root.layer.clone();
        // The game's last crash, with what to try for its kind and the report.
        if self.last_crash.as_ref().is_none_or(|(read, _)| read.elapsed() >= std::time::Duration::from_secs(3)) {
            self.last_crash = Some((std::time::Instant::now(), services::last_crash(layer.as_ref())));
        }
        let crash = self.last_crash.as_ref().and_then(|(_, crash)| crash.clone());
        if let Some(crash) = crash {
            head(ui, self.t("grp_crash"), false);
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
        }
        head(ui, self.t("grp_files"), false);
        self.toggle_card(ui, "save_backup", "save_backup", "save_backup_note", true);
        self.data_folder_card(ui, bw);
        self.toggle_card(ui, "memory_check", "mem_check", "mem_check_note", true);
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
        card_help(ui, self.t("t_saves"), self.help_of("t_saves_note", None), None, |ui| {
            if button(ui, self.t("b_open"), false, bw, 32.0).clicked() {
                act = "saves";
            }
            if button(ui, self.t("b_import"), false, bw, 32.0).clicked() {
                act = "import";
            }
        });
        // A save of a PlayStation 5 or an Xbox, where clancy.exe takes one.
        if self.has_cap(caps::SAVE_IMPORT) {
            let why = self.task.is_some().then(|| Why { text: self.t("why_busy"), fix: None });
            card_help(ui, self.t("csave"), self.help_of("csave_note", None), why, |ui| {
                if button(ui, self.t("csave_file"), false, bw, 32.0).clicked() {
                    act = "console_file";
                }
                if button(ui, self.t("csave_folder"), false, bw, 32.0).clicked() {
                    act = "console_folder";
                }
            });
        }
        // The shader caches: Clancy's (this version's and the old ones'), the driver's, and the
        // preparation of the shaders.
        head(ui, self.t("grp_cache"), false);
        let comma = self.comma();
        let sizes = self.cache_sizes.clone();
        let note = match &sizes {
            None => self.t("cache_measuring").to_owned(),
            Some(z) => fmt(self.t("t_cache_sizes"), &[&cachesize::gb(z.total_mb, comma), &cachesize::gb(z.total_mb.saturating_sub(z.old_mb), comma), &cachesize::gb(z.old_mb, comma)]),
        };
        card(ui, self.t("t_cache"), &format!("{note}. {}", self.t("t_cache_note")), true, |ui| {
            if button(ui, self.t("b_clear"), false, bw, 32.0).clicked() {
                act = "cache";
            }
            let old = sizes.as_ref().is_some_and(|z| !z.old.is_empty());
            if ui.add_enabled_ui(old, |ui| button(ui, self.t("b_clear_old"), false, bw, 32.0)).inner.clicked() {
                act = "cache_old";
            }
        });
        if let Some(z) = &sizes
            && !z.drivers.is_empty()
        {
            // Those under 100 MB are not named (they are emptied with the others).
            let big: Vec<_> = z.drivers.iter().filter(|(_, _, mb)| *mb >= 100).collect();
            let shown = if big.is_empty() { z.drivers.iter().collect() } else { big };
            let list = shown.iter().map(|(name, _, mb)| format!("{name} {} GB", cachesize::gb(*mb, comma))).collect::<Vec<_>>().join(" · ");
            let note = format!("{list}. {}", self.t("t_driver_cache_note"));
            card_help(ui, self.t("t_driver_cache"), Help { note: &note, more: self.more_of("t_driver_cache_note"), link: None }, None, |ui| {
                if button(ui, self.t("b_clear"), false, bw, 32.0).clicked() {
                    act = "driver_cache";
                }
            });
        }
        // Off while it runs (its time as the reason) or while a download works.
        let preparing = self.preparing.as_ref().map(|p| self.prepare_words(p).0);
        let why = match &preparing {
            Some(text) => Some(Why { text, fix: None }),
            None => self.task.is_some().then(|| Why { text: self.t("why_busy"), fix: None }),
        };
        card_help(ui, self.t("t_prepare"), self.help_of("t_prepare_note", None), why, |ui| {
            if button(ui, self.t("b_prepare"), false, bw, 32.0).clicked() {
                act = "prepare";
            }
        });
        // PLAY preparing them first after an update or another driver (it asks the first time).
        self.toggle_card(ui, "prepare_auto", "prepare_auto", "prepare_auto_note", true);
        self.cache_folder_card(ui, bw);
        self.tdr_card(ui, bw);
        // The choices as a `.ini` to share: written out, or read in (what changes is asked first).
        head(ui, self.t("grp_settings"), false);
        card_help(ui, self.t("t_share"), self.help_of("t_share_note", None), None, |ui| {
            // The controls run from the right edge: Import, then Export. A screen reader hears what each is of.
            let import = button(ui, self.t("b_set_import"), false, bw, 32.0);
            import.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, self.t("set_import_name")));
            if import.clicked() {
                act = "set_import";
            }
            let export = button(ui, self.t("b_set_export"), false, bw, 32.0);
            export.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, self.t("set_export_name")));
            if export.clicked() {
                act = "set_export";
            }
        });
        head(ui, self.t("grp_launcher"), false);
        self.toggle_card(ui, "close_on_play", "close_on_play", "", true);
        card(ui, self.t("t_reset"), self.t("t_reset_note"), true, |ui| {
            if button(ui, self.t("b_reset"), false, bw, 32.0).clicked() {
                act = "reset";
            }
        });
        // F10's own options back to their default (the game closed): the launcher's choices stay.
        card(ui, self.t("t_reset_game"), self.t("t_reset_game_note"), true, |ui| {
            let reset = button(ui, self.t("b_reset"), false, bw, 32.0);
            reset.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, self.t("t_reset_game")));
            if reset.clicked() {
                act = "reset_game";
            }
        });
        card(ui, self.t("t_page"), self.t("t_page_note"), true, |ui| {
            if button(ui, self.t("b_open"), false, bw, 32.0).clicked() {
                act = "page";
            }
        });
        card_help(ui, self.t("t_donate"), self.help_of("t_donate_note", None), None, |ui| {
            // The controls run from the right edge: PIX's page, the PIX code, then Ko-fi's.
            if button(ui, self.t("b_donate"), false, bw, 32.0).on_hover_text(self.t("donate_tip")).clicked() {
                act = "donate";
            }
            if button(ui, self.t("b_pix_copy"), false, bw, 32.0).clicked() {
                act = "pix";
            }
            if button(ui, self.t("donate_kofi"), false, bw, 32.0).on_hover_text(self.t("donate_kofi_tip")).clicked() {
                act = "kofi";
            }
        });
        // The update's progress is in the footer, whatever the page (the updates are Support's top).
        if matches!(act, "logs" | "saves" | "import" | "zip" | "cache") && layer.is_none() {
            self.say(self.t("m_no_layer"), Kind::Warning);
            return;
        }
        match act {
            "logs" | "saves" => {
                if let Some(l) = layer {
                    let d = l.home.join(if act == "logs" { "logs" } else { "data" });
                    let _ = std::fs::create_dir_all(&d);
                    paths::open(&d.display().to_string());
                }
            }
            "zip" => {
                if let Some(l) = layer
                    && services::log_zip(&l).is_none()
                {
                    self.say(self.t("m_no_zip"), Kind::Warning);
                }
            }
            "cache_old" => {
                if let Some(z) = &self.cache_sizes {
                    let ask = fmt(self.t("m_cache_old_ask"), &[&cachesize::gb(z.old_mb, self.comma())]);
                    self.ask(ask, Kind::Question, Then::RemoveOld(z.old.clone()));
                }
            }
            "driver_cache" => {
                if let Some(z) = &self.cache_sizes {
                    let total: u64 = z.drivers.iter().map(|(_, _, mb)| mb).sum();
                    let ask = fmt(self.t("m_driver_ask"), &[&cachesize::gb(total, self.comma())]);
                    self.ask(ask, Kind::Question, Then::ClearDriver(z.drivers.iter().map(|(_, d, _)| d.clone()).collect()));
                }
            }
            "cache" => {
                if let Some(l) = layer {
                    if self.game_running_here() {
                        self.say(self.t("m_close_game"), Kind::Warning);
                    } else {
                        let dir = paths::cache_dir(&l.home, self.s.get("cache_dir"));
                        // The size measured in the background (`cachesize`), not counted again here.
                        let mb = self.cache_sizes.as_ref().map_or_else(|| "?".to_owned(), |z| z.total_mb.to_string());
                        let ask = fmt(self.t("m_clear"), &[&mb]);
                        self.ask(ask, Kind::Question, Then::ClearCache(dir));
                    }
                }
            }
            "import" => {
                // A backup is the likeliest pick: the dialog opens on the backups folder.
                if self.game_running_here() {
                    self.say(self.t("m_close_game"), Kind::Warning);
                } else if let Some((layer, _)) = self.title_data()
                    && !self.picking()
                {
                    let backups = layer.home.join("backups");
                    let start = if backups.is_dir() { backups } else { self.root.dir.clone() };
                    let (tx, rx) = channel();
                    let (title, start) = (self.t("import_pick").to_owned(), start.display().to_string());
                    std::thread::spawn(move || {
                        let _ = tx.send(paths::pick_folder(&title, &start, false));
                    });
                    self.folder_rx = Some((rx, "import"));
                }
            }
            "console_file" | "console_folder" => {
                if self.game_running_here() {
                    self.say(self.t("m_close_game"), Kind::Warning);
                } else if self.title_data().is_some() && !self.picking() {
                    let (tx, rx) = channel();
                    let (title, folder) = (self.t("csave_pick").to_owned(), act == "console_folder");
                    std::thread::spawn(move || {
                        let _ = tx.send(if folder { paths::pick_folder(&title, "", false) } else { paths::pick_any_file(&title) });
                    });
                    self.folder_rx = Some((rx, "console_save"));
                }
            }
            "reset" => self.ask(self.t("m_reset"), Kind::Question, Then::Reset),
            "reset_game" => self.ask_reset_game(),
            "set_export" => self.pick_settings_file(true),
            "set_import" => self.pick_settings_file(false),
            "page" => paths::open(paths::REPO_URL),
            "donate" => paths::open(paths::DONATE_URL),
            "kofi" => paths::open(paths::KOFI_URL),
            "prepare" => self.prepare_shaders(),
            "pix" => {
                ui.ctx().copy_text(paths::PIX_CODE.to_owned());
                self.say(self.t("m_pix_copied"), Kind::Info);
            }
            _ => {}
        }
    }
}

/// How long ago a look ended, as the text key of its words and the number they hold: just now
/// under a minute, minutes under an hour, then hours.
fn ago_words(since: std::time::Duration) -> (&'static str, u64) {
    let minutes = since.as_secs() / 60;
    match minutes {
        0 => ("upd_checked_now", 0),
        1..=59 => ("upd_checked_min", minutes),
        _ => ("upd_checked_hour", minutes / 60),
    }
}

/// The versions the list drew, with what each offered (a text key), in order: for a test.
#[cfg(test)]
pub(super) fn versions_drawn_id() -> egui::Id {
    egui::Id::unique("versions_drawn")
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::super::tests::folder;
    use super::*;

    #[test]
    fn a_look_is_told_in_minutes_then_hours() {
        let at = |secs| ago_words(Duration::from_secs(secs));
        assert_eq!(at(0), ("upd_checked_now", 0));
        assert_eq!(at(59), ("upd_checked_now", 0));
        assert_eq!(at(60), ("upd_checked_min", 1));
        assert_eq!(at(5 * 60 + 30), ("upd_checked_min", 5));
        assert_eq!(at(59 * 60 + 59), ("upd_checked_min", 59));
        assert_eq!(at(60 * 60), ("upd_checked_hour", 1));
        assert_eq!(at(3 * 60 * 60 + 59 * 60), ("upd_checked_hour", 3));
        assert_eq!(at(50 * 60 * 60), ("upd_checked_hour", 50));
    }

    /// A frame's texts, each with where it lies, and its filled rectangles (the cards, the buttons) with their fill.
    type Painted = (Vec<(String, Rect)>, Vec<(Color32, Rect)>);

    /// The words of every text shape of a frame and every filled rectangle.
    fn words(out: &egui::FullOutput) -> Painted {
        fn walk(shape: &egui::epaint::Shape, texts: &mut Vec<(String, Rect)>, rects: &mut Vec<(Color32, Rect)>) {
            match shape {
                egui::epaint::Shape::Text(t) => texts.push((t.galley.job.text.clone(), t.visual_bounding_rect())),
                egui::epaint::Shape::Rect(r) => rects.push((r.fill, r.rect)),
                egui::epaint::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, texts, rects)),
                _ => {}
            }
        }
        let (mut texts, mut rects) = (Vec::new(), Vec::new());
        out.shapes.iter().for_each(|s| walk(&s.shape, &mut texts, &mut rects));
        (texts, rects)
    }

    /// The section drawn once: what it said, the rows it noted for the search and where it lay.
    struct Drawn {
        said: Vec<String>,
        /// Its texts and where each was painted, and its filled rectangles.
        placed: Vec<(String, Rect)>,
        rects: Vec<(Color32, Rect)>,
        rows: Vec<(bool, String)>,
        area: Rect,
    }

    impl Drawn {
        fn has(&self, text: &str) -> bool {
            self.said.iter().any(|w| w == text)
        }
    }

    /// The section drawn once in `width`.
    fn draw(app: &mut App, ctx: &egui::Context, width: f32) -> Drawn {
        ctx.data_mut(|d| d.remove_temp::<Vec<(bool, String)>>(drawn_id()));
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 900.0))), ..Default::default() };
        let mut area = Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            area = ui
                .scope(|ui| {
                    ui.set_max_width(width);
                    app.update_section(ui);
                })
                .response
                .rect;
        });
        let (placed, rects) = words(&out);
        out.textures_delta.clear();
        Drawn {
            said: placed.iter().map(|(w, _)| w.clone()).collect(),
            placed,
            rects,
            rows: ctx.data(|d| d.get_temp::<Vec<(bool, String)>>(drawn_id())).unwrap_or_default(),
            area,
        }
    }

    /// L4: the card at the top of Support is drawn in each state, at the narrowest and the widest
    /// the page runs: the version in it, the state in words, when it was (only after an answer),
    /// the button to look now, a new version's two buttons only where there is one (and while a
    /// look for a newer is under way); the rows noted for the search are the same in all.
    #[test]
    fn the_update_card_is_drawn_in_every_state() {
        let (dir, mut app) = folder("update-card");
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx);
        app.root.version = "1.9.9".to_owned();
        let new = update::release_of_tag("v1.9.10").unwrap();
        let test = update::release_of_tag("v1.9.10-test.1").unwrap();
        let t = |app: &App, key: &str| app.t(key).to_owned();
        let error = "error sending request for url (https://github.com/releases/latest)";
        let mut heights = std::collections::HashMap::new();
        let states = ["idle", "checking", "latest", "new", "test", "failed", "dev", "rechecking"];
        for width in [360.0, CONTENT_W] {
            for state in states {
                let (_tx, rx) = channel();
                let checking = |before: Check| Check::Checking { rx, asked: true, before: Box::new(before) };
                app.check = match state {
                    "idle" => Check::Idle,
                    "checking" => checking(Check::Latest),
                    "rechecking" => checking(Check::New(new.clone())),
                    "latest" => Check::Latest,
                    "new" => Check::New(new.clone()),
                    "test" => Check::New(test.clone()),
                    "failed" => Check::Failed(error.to_owned()),
                    _ => Check::Dev,
                };
                // A look that got an answer ended just now (the failed one got none).
                app.checked = Some(Instant::now());
                app.looked = matches!(state, "latest" | "new" | "test").then(Instant::now);
                let drawn = draw(&mut app, &ctx, width);
                let at = format!("{state} at {width}");
                assert!(drawn.area.width() <= width + 0.5, "{at}: {} wide", drawn.area.width());
                assert!(drawn.has("v1.9.9"), "{at}: the version: {:?}", drawn.said);
                assert!(drawn.has(&t(&app, "b_check")), "{at}: Check now: {:?}", drawn.said);
                assert!(drawn.has(&t(&app, "t_update").to_uppercase()), "{at}: its heading: {:?}", drawn.said);
                // What it noted for the search: the heading, the card, its "Other versions", the
                // switch of the test builds.
                let rows: Vec<_> = drawn.rows.iter().map(|(heading, title)| (*heading, title.as_str())).collect();
                assert_eq!(rows, [(true, app.t("t_update")), (false, app.t("upd_installed")), (false, app.t("upd_versions")), (false, app.t("upd_tests"))], "{at}");
                let state_words = match state {
                    "idle" => t(&app, "upd_idle"),
                    "checking" | "rechecking" => t(&app, "upd_checking"),
                    "latest" => t(&app, "upd_latest"),
                    "new" => fmt(app.t("home_upd"), &["1.9.10"]),
                    "test" => format!("{} ({})", fmt(app.t("home_upd"), &["1.9.10-test.1"]), app.t("upd_tests")),
                    "failed" => fmt(app.t("upd_failed"), &[error]),
                    _ => t(&app, "upd_dev"),
                };
                assert!(drawn.has(&state_words), "{at}: {state_words}: {:?}", drawn.said);
                // When: after an answer, not after a failure, not while a look is under way, not in a source tree.
                let ago = drawn.has(app.t("upd_checked_now"));
                assert_eq!(ago, matches!(state, "latest" | "new" | "test"), "{at}: when");
                assert!(!drawn.said.iter().any(|w| w.starts_with("Checked ") && state == "failed"), "{at}: a failure is not a look");
                // A new version's two buttons, and no others.
                let label = fmt(app.t("b_update"), &[&new.version_text()]);
                let label_test = fmt(app.t("b_update"), &[&test.version_text()]);
                let offered = matches!(state, "new" | "test" | "rechecking");
                assert_eq!(drawn.has(&label) || drawn.has(&label_test), offered, "{at}: Update");
                assert_eq!(drawn.has(&t(&app, "b_notes")), offered, "{at}: Release notes");
                heights.insert((width as u32, state), drawn.area.height());
            }
        }
        // The section less its heading and the switch of the test builds under the card: the card.
        for width in [360, CONTENT_W as u32] {
            let around = {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 900.0))), ..Default::default() };
                let mut h = 0.0;
                let mut out = ctx.run_ui(input, |ui| {
                    h = ui
                        .scope(|ui| {
                            ui.set_max_width(width as f32);
                            head(ui, "Updates", true);
                            app.toggle_card(ui, "update_tests", "upd_tests", "upd_tests_note", true);
                            ui.add_space(SP_XS);
                        })
                        .response
                        .rect
                        .height();
                });
                out.textures_delta.clear();
                h
            };
            let card = |state| heights[&(width, state)] - around;
            // One line for the version, one for its state, the button beside them; under them the
            // row of "Other versions" (a small button, the space above it and the line's spacing).
            let others = CTL_H_SM + 2.0 * SP_SM;
            assert!(card("latest") < 100.0 + others && card("idle") < 80.0 + others && card("checking") <= card("latest"), "{width}: {} and {}", card("latest"), card("idle"));
            // A new version has its buttons under the words: taller by a row of buttons; a look for a newer one keeps them.
            let more = card("new") - card("latest");
            assert!((30.0..80.0).contains(&more), "{width}: {} and {}", card("new"), card("latest"));
            assert!(card("rechecking") > card("checking") + 30.0, "{width}: the buttons stay while it looks");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// N4: a new test build's two buttons in the narrowest card, in each language (the longest
    /// words in German and French): nothing runs out of the card, the second button goes under the first.
    #[test]
    fn a_new_versions_buttons_wrap_in_the_narrowest_card() {
        let (dir, mut app) = folder("update-wrap");
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx);
        app.root.version = "1.9.9".to_owned();
        let test = update::release_of_tag("v1.9.10-test.1").unwrap();
        app.check = Check::New(test.clone());
        app.checked = Some(Instant::now());
        app.looked = Some(Instant::now());
        let width = 360.0;
        for lang in Lang::ALL {
            app.lang = lang;
            let drawn = draw(&mut app, &ctx, width);
            let at = lang.code();
            let (update, notes) = (fmt(app.t("b_update"), &[&test.version_text()]), app.t("b_notes"));
            assert!(drawn.has(&update) && drawn.has(notes), "{at}: both buttons: {:?}", drawn.said);
            // The card is the rectangle of the card's fill; its buttons (and what else is filled in it)
            // lie inside its margin, on the page's width (an area grows to what overflows it).
            let card = drawn.rects.iter().find(|(fill, _)| *fill == c::CARD).map(|(_, r)| *r).expect("the card");
            assert!(card.right() <= drawn.area.left() + width + 0.5, "{at}: the card is {card:?}");
            let inner = card.shrink(SP_LG + 1.0);
            for (_, rect) in drawn.rects.iter().filter(|(fill, r)| *fill != c::CARD && card.contains_rect(*r) && *r != card) {
                assert!(inner.x_range().contains(rect.left() + 0.5) && rect.right() <= inner.right() + 0.5, "{at}: a button runs out of the card's margin: {rect:?} in {inner:?}");
            }
            // The wide ones go one under the other; where both fit in a line they may stay in it.
            let place = |text: &str| drawn.placed.iter().find(|(w, _)| w == text).map(|(_, r)| *r).unwrap();
            let (a, b) = (place(&update), place(notes));
            assert!(a.right() <= b.left() || b.right() <= a.left() || a.bottom() <= b.top() || b.bottom() <= a.top(), "{at}: the buttons' words overlap");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// L4: the old entry lower on the page is gone: the page has one place to look for a new
    /// version and one switch for the test builds.
    #[test]
    fn support_has_one_update_entry_and_it_is_the_first_thing_on_the_page() {
        let (dir, mut app) = folder("update-once");
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx);
        app.check = Check::Latest;
        ctx.data_mut(|d| d.remove_temp::<Vec<(bool, String)>>(drawn_id()));
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 900.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| app.page_support(ui));
        });
        let said: Vec<String> = words(&out).0.into_iter().map(|(w, _)| w).collect();
        out.textures_delta.clear();
        let drawn = ctx.data(|d| d.get_temp::<Vec<(bool, String)>>(drawn_id())).unwrap_or_default();
        assert_eq!(drawn.first(), Some(&(true, app.t("t_update").to_owned())), "the updates come first");
        assert_eq!(drawn.iter().filter(|(_, t)| t == app.t("upd_tests")).count(), 1);
        assert_eq!(drawn.iter().filter(|(_, t)| t == app.t("upd_installed")).count(), 1);
        assert_eq!(said.iter().filter(|w| *w == app.t("b_check")).count(), 1, "one button to look now");
        assert_eq!(said.iter().filter(|w| *w == app.t("upd_latest")).count(), 1, "one state line");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Support's list of versions, drawn from a list read: each version once with its day, the
    /// action that fits it (update, back to it, reinstall), test builds only with the channel on
    /// but the one installed; the card's "Other versions" and "Back to" are noted for the search.
    #[test]
    fn the_versions_list_offers_the_right_action_on_each_row() {
        let (dir, mut app) = folder("versions-list");
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx);
        app.root.version = "1.9.8".to_owned();
        app.check = Check::Latest;
        let listed = |tag: &str, date: &str| update::Listed { release: update::release_of_tag(tag).unwrap(), date: date.to_owned(), size: Some(19 << 20) };
        let list = vec![listed("v1.9.10", "2026-12-15"), listed("v1.9.9-test.1", "2026-12-10"), listed("v1.9.8", "2026-12-02"), listed("v1.9.7", "2026-11-20")];
        // Read just now: the panel asks for nothing.
        app.versions.list = Some((Instant::now(), list));
        app.versions.open = true;
        let rows = |app: &mut App| {
            ctx.data_mut(|d| d.remove_temp::<Vec<(String, &'static str)>>(versions_drawn_id()));
            let drawn = draw(app, &ctx, CONTENT_W);
            assert!(app.versions.rx.is_none(), "a fresh list is not read again");
            (ctx.data(|d| d.get_temp::<Vec<(String, &'static str)>>(versions_drawn_id())).unwrap_or_default(), drawn)
        };
        let (got, drawn) = rows(&mut app);
        assert_eq!(got, [("v1.9.10".to_owned(), "b_ver_update"), ("v1.9.8".to_owned(), "b_ver_reinstall"), ("v1.9.7".to_owned(), "b_ver_back")]);
        for w in ["2026-12-15", "2026-11-20", app.t("upd_tag_installed"), app.t("b_ver_update"), app.t("b_ver_back"), app.t("b_ver_reinstall"), app.t("upd_versions"), app.t("b_versions_hide")] {
            assert!(drawn.has(w), "{w}: {:?}", drawn.said);
        }
        assert!(!drawn.has(app.t("upd_tag_test")));
        // No version of before: no "Back to"; the search knows "Other versions" under Updates.
        let titles: Vec<&str> = drawn.rows.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(titles, [app.t("t_update"), app.t("upd_installed"), app.t("upd_versions"), app.t("upd_tests")]);
        // The test channel on: the test build too, as an update.
        app.s.set("update_tests", "on");
        let (got, drawn) = rows(&mut app);
        assert_eq!(got.iter().map(|(v, a)| (v.as_str(), *a)).collect::<Vec<_>>(), [("v1.9.10", "b_ver_update"), ("v1.9.9-test.1", "b_ver_update"), ("v1.9.8", "b_ver_reinstall"), ("v1.9.7", "b_ver_back")]);
        assert!(drawn.has(app.t("upd_tag_test")));
        // A version of before: the card's "Back to" with it, noted for the search, as the index has it.
        app.s.set("prev_version", "1.9.7");
        let (_, drawn) = rows(&mut app);
        assert!(drawn.has(&fmt(app.t("b_back_to"), &["1.9.7"])), "{:?}", drawn.said);
        assert!(drawn.rows.iter().any(|(h, t)| !h && t == app.t("upd_back")));
        // Closed: the card's button only.
        app.versions.open = false;
        let (got, drawn) = rows(&mut app);
        assert!(got.is_empty() && drawn.has(app.t("b_versions")));
        // A list kept and a new read that failed: the rows, its words and the button to try again.
        app.versions.open = true;
        app.versions.error = Some("rate limited".to_owned());
        let (got, drawn) = rows(&mut app);
        assert_eq!(got.len(), 4);
        assert!(drawn.has(&fmt(app.t("upd_list_failed"), &["rate limited"])) && drawn.has(app.t("b_retry")));
        // A failed read: its words and the button to try again, no rows.
        app.versions.open = true;
        app.versions.list = None;
        app.versions.error = Some("rate limited".to_owned());
        let (got, drawn) = rows(&mut app);
        assert!(got.is_empty());
        assert!(drawn.has(&fmt(app.t("upd_list_failed"), &["rate limited"])) && drawn.has(app.t("b_retry")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
