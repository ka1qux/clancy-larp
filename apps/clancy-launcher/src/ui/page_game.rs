//! The Game page.

use super::*;

impl App {
    pub(super) fn page_game(&mut self, ui: &mut egui::Ui) {
        if let Some(r) = self.check.release() {
            let mut title = fmt(self.t("home_upd"), &[&r.version_text()]);
            if r.is_test() {
                title = format!("{title} ({})", self.t("upd_tests"));
            }
            let b = fmt(self.t("b_update"), &[&r.version_text()]);
            let url = r.notes_url();
            let (mut go, mut notes) = (false, false);
            let why = self.task.is_some().then(|| Why { text: self.t("why_busy"), fix: None });
            let top = ui.cursor().top();
            card_help(ui, &title, Help { note: self.t("home_upd_note"), more: self.more_of("home_upd_note"), link: None }, why, |ui| {
                go = button(ui, &b, false, 120.0, 32.0).clicked();
                notes = button(ui, self.t("b_notes"), false, 120.0, 32.0).clicked();
            });
            // The block's "is out" clicked: this row brought into sight.
            if std::mem::take(&mut self.upd_scroll) {
                ui.scroll_to_rect(Rect::from_min_max(pos2(ui.min_rect().left(), top), ui.cursor().left_top()), Some(Align::Min));
            }
            if notes {
                paths::open(&url);
            }
            if go {
                self.on_update();
            }
        }
        // A driver of the card older than half a year: said, with the maker's page, until the
        // player dismisses it for that driver (a laptop maker's driver may be all there is).
        if let Some(d) = self.hw.as_ref().and_then(|h| h.driver.clone())
            && d.age_days() > system::DRIVER_OLD_DAYS
            && self.s.get("driver_dismissed") != d.version
        {
            let note = fmt(self.t("drv_old_note"), &[&d.month_year(), &d.version]);
            let (mut open, mut dismiss) = (false, false);
            card(ui, self.t("drv_old"), &note, true, |ui| {
                open = button(ui, self.t("b_driver"), false, 120.0, 32.0).clicked();
                dismiss = button(ui, self.t("b_driver_dismiss"), false, 120.0, 32.0).clicked();
            });
            if open {
                paths::open(d.page);
            }
            if dismiss {
                self.s.set("driver_dismissed", d.version.as_str());
            }
        }
        // Windows holding the PC below its speed (battery saver, the battery, a saving plan or
        // power mode): said while it lasts, read again every few seconds.
        if self.power.0.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(5)) {
            self.power = (Some(std::time::Instant::now()), system::power_limit());
        }
        if let Some(why) = self.power.1 {
            banner(ui, &fmt(self.t("power_note"), &[self.t(why)]), true);
        }
        // RivaTuner's overlay running while OptiScaler (its dxgi.dll beside clancy.exe) can make
        // frames: a player's game stopped at every present of the generated frames. Read again
        // every few seconds.
        if self.rtss.0.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(5)) {
            let optiscaler = self.root.layer.as_ref().is_some_and(|l| l.bin.join("dxgi.dll").is_file());
            self.rtss = (Some(std::time::Instant::now()), optiscaler && paths::rtss_running());
        }
        if self.rtss.1 {
            banner(ui, self.t("rtss_note"), true);
        }
        head(ui, self.t("grp_game"), true);
        // The game folder: a field and Browse.
        let mut dir = self.s.get("game_dir").to_owned();
        let mut browse = false;
        let folder = egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 13)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(self.t("game_folder")).font(title_font()));
            ui.label(RichText::new(self.t("browse_desc")).font(desc()).color(c::SUB));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let bw = ui.fonts_mut(|f| f.layout_no_wrap(self.t("browse").to_owned(), body(), c::TEXT).size().x) + 36.0;
                ui.add_sized(vec2(ui.available_width() - bw - 10.0, 32.0), egui::TextEdit::singleline(&mut dir).font(body()).align(Align2::LEFT_CENTER).margin(vec2(10.0, 6.0)));
                browse = button(ui, self.t("browse"), false, bw, 32.0).clicked();
            });
        });
        ui.painter().hline(folder.response.rect.x_range(), folder.response.rect.bottom() + 0.5, Stroke::new(1.0, c::LINE));
        ui.add_space(1.0);
        seek(ui, self.t("game_folder"), folder.response.rect, false);
        self.s.set("game_dir", dir.trim_end_matches('\\'));
        if browse {
            self.browse_game_dir();
        }
        // The suggestion for this PC.
        let note = match &self.hw {
            Some(hw) => {
                let pc = fmt(
                    self.t("reco_note"),
                    &[&hw.gpu, &format!("{:.0}", hw.vram_gb), &hw.screen_w.to_string(), &hw.screen_h.to_string(), &hw.hz.to_string(), &format!("{:.0}", hw.ram_gb)],
                );
                // The processor and the crowd and traffic suggested for it, always in sight.
                match system::population_for(hw) {
                    Some(part) => format!("{pc}\n{}", fmt(self.t("reco_cpu"), &[&system::cpu_short(&hw.cpu), &hw.threads.to_string(), part])),
                    None => pc,
                }
            }
            None => self.t("reco_wait").to_owned(),
        };
        let mut reco = false;
        let has_hw = self.hw.is_some();
        card(ui, self.t("reco"), &note, true, |ui| {
            ui.add_enabled_ui(has_hw, |ui| reco = button(ui, self.t("b_reco"), false, 120.0, 32.0).clicked());
        });
        if reco {
            self.recommend(false, false);
        }
        self.picker_card(ui, "console", "console", "console_note", true);
        self.picker_card(ui, "language", "game_language", "game_language_note", true);
        self.picker_card(ui, "prompts", "prompts", "prompts_note", true);
        self.toggle_card(ui, "skip_intro", "skip_intro", "skip_intro_note", true);
    }

    /// Home's status: each part Clancy needs or may use, found or not, with what mends it.
    pub(super) fn status_rows(&self) -> Vec<StatusRow> {
        let layer = self.root.layer.clone();
        let l = layer.as_ref();
        // The cache's size, measured on a thread of its own (`cachesize`, as on Support): a large
        // cache on a slow disk held the window here.
        let cache_mb = self.cache_sizes.as_ref().map(|z| z.total_mb);
        let mut rows: Vec<StatusRow> = Vec::new();
        let mut push = |key: &'static str, dot: Dot, value: String, tip: String, fix: Option<Fix>| rows.push(StatusRow { key, dot, value, tip, fix });
        let found = self.t("found").to_owned();
        let path = |p: Option<PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_default();
        match l {
            Some(layer) => push("st_layer", Dot::Good, found.clone(), layer.exe.display().to_string(), None),
            None => push("st_layer", Dot::Bad, self.t("not_found").to_owned(), String::new(), None),
        }
        // A card without mesh shaders and barycentrics cannot run the game (1.8.7).
        // OptiScaler made the card pass for another (1.9): Windows' own name is used.
        if let Some(hw) = self.hw.as_ref()
            && let Some(said) = &hw.spoofed
        {
            push("st_gpu", Dot::Warn, self.t("gpu_spoofed").to_owned(), fmt(self.t("m_gpu_spoofed"), &[said, &hw.gpu]), None);
        }
        if let Some(hw) = self.hw.as_ref().filter(|h| h.unsupported) {
            push("st_gpu", Dot::Bad, self.t("gpu_unsupported").to_owned(), fmt(self.t(hw.unsupported_key()), &[&hw.gpu, &hw.refusal_detail()]), None);
        }
        if play::has_agility(l) {
            push("st_agility", Dot::Good, found.clone(), path(l.map(|l| l.bin.join("D3D12").join("D3D12Core.dll"))), None);
        } else {
            push("st_agility", Dot::Bad, self.t("agility_missing").to_owned(), paths::AGILITY_PAGE.to_owned(), Some(Fix::Get(deps::Set::Agility)));
        }
        if play::has_fsr(l) {
            push("st_fsr", Dot::Good, found.clone(), path(l.map(|l| l.bin.join("fsr"))), None);
        } else {
            push("st_fsr", Dot::Warn, self.t("fsr_missing").to_owned(), paths::FSR_PAGE.to_owned(), Some(Fix::Get(deps::Set::Fsr)));
        }
        if self.has_nvidia {
            if play::has_dlss_all(l) {
                push("st_dlss", Dot::Good, found.clone(), path(l.map(|l| l.bin.join("dlss"))), None);
            } else if play::has_dlss(l) {
                // A folder from before 1.9: upscaling here, Ray Reconstruction not.
                push("st_dlss", Dot::Warn, self.t("dlss_no_rr").to_owned(), paths::DLSS_PAGE.to_owned(), Some(Fix::Get(deps::Set::Dlss)));
            } else {
                push("st_dlss", Dot::Warn, self.t("dlss_missing").to_owned(), paths::DLSS_PAGE.to_owned(), Some(Fix::Get(deps::Set::Dlss)));
            }
        }
        if play::has_xess(l) {
            push("st_xess", Dot::Good, found.clone(), path(l.map(|l| l.bin.join("xess"))), None);
        } else {
            push("st_xess", Dot::Warn, self.t("xess_missing").to_owned(), paths::XESS_PAGE.to_owned(), Some(Fix::Get(deps::Set::Xess)));
        }
        // Streamline: NVIDIA cards only (DLSS frame generation's other backend, OptiScaler's way in).
        if self.has_nvidia {
            if play::has_streamline(l) {
                push("st_streamline", Dot::Good, found.clone(), path(l.map(|l| l.bin.join("streamline"))), None);
            } else {
                push("st_streamline", Dot::Warn, self.t("streamline_missing").to_owned(), paths::STREAMLINE_PAGE.to_owned(), Some(Fix::Get(deps::Set::Streamline)));
            }
        }
        if self.s.on("sdl_pads") {
            if play::has_sdl(l) {
                push("st_sdl", Dot::Good, found.clone(), path(l.map(|l| l.bin.join("sdl"))), None);
            } else {
                push("st_sdl", Dot::Warn, self.t("sdl_missing").to_owned(), paths::SDL_PAGE.to_owned(), Some(Fix::Get(deps::Set::Sdl)));
            }
        }
        // Resizable BAR: the game's buffers written straight into the card's memory (1.7.1);
        // without it each frame takes longer to prepare.
        // Off in use but on in the card (or unknown): this Windows or driver gives no way to map
        // it, not the BIOS (1.7.5: the card was said off when it was on).
        match self.hw.as_ref().map(|h| (h.rebar, h.bar)) {
            // A card with no Resizable BAR at all: nothing to turn on, said plainly.
            _ if self.hw.as_ref().is_some_and(|h| h.bar_none) => push("st_rebar", Dot::Warn, self.t("rebar_none").to_owned(), self.t("rebar_none_tip").to_owned(), None),
            Some((Some(true), _)) => push("st_rebar", Dot::Good, self.t("rebar_on").to_owned(), self.t("rebar_tip").to_owned(), None),
            Some((Some(false), Some(false))) => push("st_rebar", Dot::Warn, self.t("rebar_off").to_owned(), self.t("rebar_tip").to_owned(), None),
            Some((Some(false), _)) => push("st_rebar", Dot::Warn, self.t("rebar_unused").to_owned(), self.t("rebar_unused_tip").to_owned(), None),
            _ => {}
        }
        if let Some(d) = self.hw.as_ref().and_then(|h| h.driver.clone()) {
            let old = d.age_days() > system::DRIVER_OLD_DAYS;
            let text = fmt(self.t(if old { "drv_state_old" } else { "drv_state" }), &[&d.month_year(), &d.version]);
            push("st_driver", if old { Dot::Warn } else { Dot::Good }, text, d.page.to_owned(), None);
        }
        let dir = self.s.get("game_dir").trim().to_owned();
        let game = match self.game_state() {
            GameExe::Ok => (Dot::Good, self.t("game_ok").to_owned()),
            GameExe::Empty(n) => (Dot::Bad, fmt(self.t("game_empty"), &[&paths::format_bytes(n)])),
            GameExe::Cloud => (Dot::Bad, self.t("game_cloud").to_owned()),
            GameExe::Missing => (Dot::Bad, if dir.is_empty() { self.t("game_none") } else { self.t("game_wrong") }.to_owned()),
        };
        let browse = (game.0 != Dot::Good).then_some(Fix::Browse);
        push("st_game", game.0, game.1, dir, browse);
        match (l, cache_mb) {
            (Some(layer), Some(mb)) => push(
                "st_cache",
                Dot::Good,
                if mb == 0 { self.t("cache_empty").to_owned() } else { fmt(self.t("cache_mb"), &[&mb.to_string()]) },
                paths::cache_dir(&layer.home, self.s.get("cache_dir")).display().to_string(),
                None,
            ),
            (Some(_), None) => push("st_cache", Dot::Good, self.t("cache_measuring").to_owned(), String::new(), None),
            _ => push("st_cache", Dot::Bad, "-".to_owned(), String::new(), None),
        }
        rows
    }

    /// Home's status, a group under the block: its heading with the count and the problems
    /// (opens and closes it), then the rows in a card, each with its pill.
    pub(super) fn status_group(&mut self, ui: &mut egui::Ui) {
        let rows = self.status_rows();
        let problems = rows.iter().filter(|r| r.dot != Dot::Good).count();
        ui.add_space(SP_LG);
        let title = format!("{} ({})", self.t("grp_status").to_uppercase(), rows.len());
        let head_resp = ui
            .horizontal(|ui| {
                let mut job = egui::text::LayoutJob::default();
                job.append(&title, 0.0, egui::TextFormat { font_id: cond(10.0), color: c::SUB, extra_letter_spacing: 0.6, ..Default::default() });
                let galley = ui.painter().layout_job(job);
                let w = 16.0 + SP_SM + galley.size().x;
                let (r, resp) = ui.allocate_exact_size(vec2(w, CTL_H_SM), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, self.status_open, &title));
                let color = if resp.hovered() { c::TEXT } else { c::SUB };
                chevron(ui, Rect::from_center_size(pos2(r.left() + 8.0, r.center().y), vec2(14.0, 14.0)), color, self.status_open);
                ui.painter().galley(pos2(r.left() + 16.0 + SP_SM, r.center().y - galley.size().y / 2.0), galley, color);
                if resp.has_focus() {
                    focus_ring(ui, r, R_SM);
                }
                // The problems at a glance while it is closed.
                if problems > 0 && !self.status_open {
                    let bad = rows.iter().any(|r| r.dot == Dot::Bad);
                    pill(ui, &problems.to_string(), if bad { Dot::Bad } else { Dot::Warn });
                }
                resp
            })
            .inner;
        seek(ui, self.t("grp_status"), head_resp.rect, true);
        if head_resp.clicked() {
            self.status_open = !self.status_open;
        }
        let mut fix = None;
        if self.status_open {
            ui.add_space(SP_XS);
            fix = self.status_card(ui, &rows);
        }
        if std::mem::take(&mut self.status_scroll) {
            head_resp.scroll_to_me(Some(Align::Min));
        }
        if let Some(f) = fix {
            self.apply_fix(f);
        }
    }

    /// The status rows in a card: the name, what was found (its path in the tip), the pill, and
    /// the fix where there is one; the fix clicked.
    fn status_card(&self, ui: &mut egui::Ui, rows: &[StatusRow]) -> Option<Fix> {
        let busy = self.task.is_some();
        let mut clicked = None;
        let frame = egui::Frame::new().fill(c::CARD).stroke(Stroke::new(1.0, c::CARD_LINE)).corner_radius(CornerRadius::same(R_LG)).inner_margin(egui::Margin::symmetric(SP_LG as i8, SP_XS as i8));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let name_w = rows.iter().map(|r| ui.fonts_mut(|f| f.layout_no_wrap(self.t(r.key).to_owned(), body(), c::TEXT).size().x)).fold(0.0, f32::max) + SP_XL;
            for (n, row) in rows.iter().enumerate() {
                let line = ui.horizontal(|ui| {
                    ui.set_min_height(CTL_H + SP_XS);
                    let w = name_w.min(ui.available_width() * 0.4);
                    ui.allocate_ui_with_layout(vec2(w, CTL_H), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(w);
                        ui.add(egui::Label::new(RichText::new(self.t(row.key)).font(body()).color(c::TEXT)).truncate());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        pill(ui, self.t(row.dot.pill()), row.dot);
                        if let Some(f) = row.fix {
                            let tip = match f {
                                Fix::Get(_) => format!("{}\n{}", self.t("get_it_tip"), row.tip),
                                _ => self.t("browse_desc").to_owned(),
                            };
                            let r = ui.add_enabled_ui(!busy || f == Fix::Browse, |ui| button(ui, self.fix_label(f), false, 0.0, CTL_H_SM)).inner;
                            if r.on_hover_text(tip).clicked() {
                                clicked = Some(f);
                            }
                        }
                        let resp = ui.add(egui::Label::new(RichText::new(&row.value).font(desc()).color(c::SUB)).truncate());
                        if !row.tip.is_empty() && row.fix.is_none() {
                            resp.on_hover_text(&row.tip);
                        }
                    });
                });
                seek(ui, self.t(row.key), line.response.rect, false);
                if n + 1 < rows.len() {
                    let r = line.response.rect;
                    ui.painter().hline(r.x_range(), r.bottom() + 0.5, Stroke::new(1.0, c::LINE));
                }
            }
        });
        clicked
    }
}

/// A state's pill: its word on its colour, faint (the word in the colour itself).
fn pill(ui: &mut egui::Ui, word: &str, dot: Dot) {
    // Red words in the red that reads as words (the dot's red is under 4.5:1 on the card).
    let ink = if dot == Dot::Bad { c::ACCENT_TEXT } else { dot.color() };
    let galley = ui.painter().layout_no_wrap(word.to_owned(), small(), ink);
    let (r, _) = ui.allocate_exact_size(vec2(galley.size().x + 2.0 * SP_SM, 20.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::same(10), dot.color().gamma_multiply(0.16));
    ui.painter().galley(pos2(r.center().x - galley.size().x / 2.0, r.center().y - galley.size().y / 2.0), galley, ink);
}
