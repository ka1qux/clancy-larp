//! The five pages the side bar shows, made of the older pages' parts: Home (the game folder,
//! the suggestion, updates and the status), Graphics (the window and the picture), Controls,
//! Mods (since 1.9; F10's own options are at the end of Graphics and Controls) and Support (the version and its
//! updates, logs, saves, the cache, the GPU timeout, the launcher, and the advanced options behind a switch).

use super::*;

impl App {
    pub(super) fn page_home(&mut self, ui: &mut egui::Ui) {
        self.hero(ui);
        ui.add_space(6.0);
        if let Some(hw) = self.hw.as_ref().filter(|h| h.unsupported) {
            banner(ui, &fmt(self.t(hw.unsupported_key()), &[&hw.gpu, &hw.refusal_detail()]), true);
        }
        // The whole status under the block (its first lines are in the block when PLAY lacks one).
        self.status_group(ui);
        self.page_game(ui);
    }

    /// Home's top: the brand's block, charcoal going into deep red, the mark faded behind. It
    /// answers "can I play, and what is missing?": ready with the PC's facts, or the first
    /// things missing each with its fix, and what to download at once (D1: offered here, asked
    /// only at PLAY). The suggestion for this PC waits here too, and a new version's line leads
    /// to its row below.
    fn hero(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let top = ui.cursor().top();
        // The block's place in the paint order, before what is laid out on it.
        let back = ui.painter().add(egui::Shape::Noop);
        let mut fix = None;
        let inner = egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 28, top: 24, bottom: 22 }).show(ui, |ui| {
            ui.set_width(width - 56.0);
            let ok = self.ok();
            let title = if ok { self.t("hero_ready") } else { self.t("hero_missing") };
            ui.label(RichText::new(title.to_uppercase()).font(cond(24.0)).color(c::TEXT));
            match self.check.release() {
                // A new version: a link to its row on this page (the red dot on Home says it too).
                Some(r) => {
                    let link = ui.add(egui::Link::new(RichText::new(fmt(self.t("upd_banner"), &[&r.version_text()])).font(desc()).color(c::ACCENT_TEXT)));
                    if link.has_focus() {
                        focus_ring(ui, link.rect, R_SM);
                    }
                    if link.clicked() {
                        self.upd_scroll = true;
                    }
                }
                None => {
                    ui.label(RichText::new(fmt(self.t("hero_sub"), &[&self.root.version])).font(desc()).color(c::SUB));
                }
            }
            ui.add_space(14.0);
            if !ok {
                if let Some(f) = self.hero_missing(ui) {
                    fix = Some(Some(f));
                }
                ui.add_space(8.0);
            }
            self.facts(ui);
            if let Some(n) = self.reco_offer {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(fmt(self.t(if n == 1 { "hero_reco_one" } else { "hero_reco" }), &[&n.to_string()])).font(desc()).color(c::TEXT));
                    if ui.add_enabled_ui(self.hw.is_some(), |ui| button(ui, self.t("b_reco"), false, 0.0, CTL_H_SM)).inner.clicked() {
                        fix = Some(None);
                    }
                });
                ui.add_space(8.0);
            }
            // After an update or another driver: PLAY prepares the shaders first (never by itself here).
            if ok && self.prepare_waits() {
                ui.add(egui::Label::new(RichText::new(self.t("hero_prepare")).font(desc()).color(c::TEXT)).wrap());
                ui.add_space(8.0);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let busy = self.preparing.is_some() || self.task.is_some();
                // What this folder lacks of the DLLs, at once (the one download a new folder needs).
                let sets = self.missing_sets();
                if !sets.is_empty()
                    && self.root.layer.is_some()
                    && ui.add_enabled_ui(!busy, |ui| button(ui, self.t("hero_get"), true, 0.0, CTL_H)).inner.on_hover_text(self.t("hero_get_tip")).clicked()
                {
                    self.start_task(Work::Deps(sets));
                }
                // The one thing to do here besides playing: Support is in the side bar.
                let tip = if self.more_of("t_prepare_note").is_empty() { self.t("t_prepare_note") } else { self.more_of("t_prepare_note") };
                if ui.add_enabled_ui(!busy, |ui| button(ui, self.t("t_prepare"), false, 0.0, CTL_H)).inner.on_hover_text(tip).clicked() {
                    self.prepare_shaders();
                }
            });
        });
        match fix {
            Some(Some(f)) => self.apply_fix(f),
            Some(None) => self.open_reco(),
            None => {}
        }
        // Behind what was laid out: the block and the mark.
        let rect = Rect::from_min_max(pos2(ui.min_rect().left(), top), pos2(ui.min_rect().left() + width, inner.response.rect.bottom()));
        let mut shapes = Vec::new();
        let mut mesh = egui::Mesh::default();
        let (left, right) = (c::HERO_RED, c::HERO_DARK);
        mesh.colored_vertex(rect.left_top(), left);
        mesh.colored_vertex(rect.right_top(), right);
        mesh.colored_vertex(rect.right_bottom(), right);
        mesh.colored_vertex(rect.left_bottom(), left);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        shapes.push(egui::Shape::mesh(mesh));
        let mark = Rect::from_center_size(pos2(rect.right() - 90.0, rect.center().y), vec2(150.0, 176.0));
        shapes.extend(super::brand::mark_shapes(mark).into_iter().map(|mut shape| {
            if let egui::Shape::Path(path) = &mut shape {
                path.fill = path.fill.gamma_multiply(0.14);
            }
            shape
        }));
        shapes.push(egui::Shape::rect_filled(Rect::from_min_size(rect.left_top(), vec2(3.0, rect.height())), 0.0, c::ACCENT));
        ui.painter().set(back, egui::Shape::Vec(shapes));
        ui.add_space(8.0);
    }

    /// The block's answer to "what is missing?": the first three of the status's problems
    /// (what stops the game first), each with its fix; the fix clicked.
    fn hero_missing(&mut self, ui: &mut egui::Ui) -> Option<Fix> {
        let rows = hero_rows(self.status_rows());
        let busy = self.task.is_some();
        let mut clicked = None;
        for row in &rows {
            egui::Sides::new().shrink_left().spacing(SP_MD).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(10.0, CTL_H_SM), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.5, row.dot.color());
                        ui.label(RichText::new(self.t(row.key)).font(body()).color(c::TEXT));
                        if !row.value.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&row.value).font(desc()).color(c::SUB)).truncate());
                        }
                    });
                },
                |ui| {
                    if let Some(f) = row.fix {
                        let label = self.fix_label(f);
                        if ui.add_enabled_ui(!busy || f == Fix::Browse, |ui| button(ui, label, false, 0.0, CTL_H_SM)).inner.clicked() {
                            clicked = Some(f);
                        }
                    }
                },
            );
        }
        clicked
    }

    /// The PC's facts in one line, a "·" between them; a dot only where there is a state to
    /// show (the driver: fine, or old).
    fn facts(&mut self, ui: &mut egui::Ui) {
        let mut facts: Vec<(String, Option<Color32>)> = Vec::new();
        if let Some(hw) = &self.hw {
            facts.push((hw.gpu.clone(), None));
            if hw.vram_gb > 0.0 {
                facts.push((format!("{:.0} GB VRAM", hw.vram_gb), None));
            }
            facts.push((format!("{:.0} GB RAM", hw.ram_gb), None));
            facts.push((format!("{}x{}  {} Hz", hw.screen_w, hw.screen_h, hw.hz), None));
            if let Some(d) = &hw.driver {
                let old = d.age_days() > system::DRIVER_OLD_DAYS;
                facts.push((format!("{} {}", self.t("hero_driver"), d.month_year()), Some(if old { c::WARN } else { c::GOOD })));
            }
        }
        facts.push((self.label_of("console", self.s.get("console")), None));
        // One wrapping line, each fact kept together.
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = ui.available_width();
        let text = |color| egui::TextFormat { font_id: small(), color, ..Default::default() };
        for (n, (f, dot)) in facts.iter().enumerate() {
            if n > 0 {
                // A line breaks after a "·", not before it.
                job.append("\u{00A0}\u{00B7} ", 0.0, text(c::DIM));
            }
            if let Some(dot) = dot {
                job.append("\u{25CF}\u{00A0}", 0.0, text(*dot));
            }
            job.append(&f.replace(' ', "\u{00A0}"), 0.0, text(c::SUB));
        }
        ui.label(job);
        ui.add_space(10.0);
    }

    pub(super) fn page_graphics(&mut self, ui: &mut egui::Ui) {
        // A long page: its sections one click away, under its title.
        jump_bar(ui, self.t("jump_to"));
        self.profile_card(ui);
        self.page_display(ui);
        ui.add_space(12.0);
        self.page_quality(ui);
        self.distances(ui);
        self.game_options(ui, false);
    }

    /// Mods (1.9: the game's options moved to Graphics and Controls).
    pub(super) fn page_game_mods(&mut self, ui: &mut egui::Ui) {
        self.page_mods(ui);
    }

    pub(super) fn page_support(&mut self, ui: &mut egui::Ui) {
        // The version and its updates first: where a player comes to see which one this is, and
        // to look for a newer one.
        self.update_section(ui);
        head(ui, self.t("grp_launcher_lang"), false);
        self.language_row(ui);
        ui.add_space(12.0);
        self.page_tools(ui);
        // Shown in full (1.9; behind a switch before, which players did not find), and before the
        // supporters, whose whole list is long.
        head(ui, self.t("tab_advanced"), false);
        // A standing word, not a state: under the heading as a note (D3).
        self.foot(ui, "adv_show_note");
        self.page_advanced(ui);
        ui.add_space(12.0);
        self.donors_section(ui);
    }
}

impl App {
    /// Support's top supporters: rank, name, message and amount, then the way to support the
    /// project.
    fn donors_section(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("donors_top"), false);
        let resp = ui.vertical(|ui| {
            if self.donors.0.is_empty() {
                ui.label(RichText::new(self.t("donors_none")).font(desc()).color(c::SUB));
            }
            for (n, d) in self.donors.0.iter().enumerate() {
                // A row: the medal and the name with the message, the amount held at the right
                // edge (a column down the list).
                let r = egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 9)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::Sides::new().shrink_left().spacing(20.0).show(
                        ui,
                        |ui| {
                            let (m, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                            ui.painter().circle_filled(m.center(), 13.0, medal_colour(n));
                            let ink = if n < 3 { c::MEDAL_INK } else { c::TEXT };
                            paint_text(ui, m.center(), Align2::CENTER_CENTER, &(n + 1).to_string(), cond(11.0), ink);
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(RichText::new(&d.name).font(title_font()).color(c::TEXT));
                                if !d.message.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(format!("\u{201c}{}\u{201d}", d.message)).font(desc()).color(c::SUB)).truncate());
                                }
                            });
                        },
                        |ui| {
                            ui.label(RichText::new(donors::reais(d.cents)).font(strong()).color(if n < 3 { medal_colour(n) } else { c::TEXT }));
                        },
                    );
                });
                let rect = r.response.rect;
                ui.painter().hline(rect.x_range(), rect.bottom() + 0.5, Stroke::new(1.0, c::LINE));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if button(ui, self.t("b_donate"), true, 0.0, 34.0).on_hover_text(self.t("donate_tip")).clicked() {
                    paths::open(paths::DONATE_URL);
                }
                ui.add_space(8.0);
                if button(ui, self.t("donate_kofi"), true, 0.0, 34.0).on_hover_text(self.t("donate_kofi_tip")).clicked() {
                    paths::open(paths::KOFI_URL);
                }
                ui.add_space(8.0);
                ui.label(RichText::new(self.t("donors_note")).font(desc()).color(c::SUB));
            });
        });
        if std::mem::take(&mut self.scroll_to_donors) {
            resp.response.scroll_to_me(Some(Align::Min));
        }
    }
}

/// The status rows Home's block lists: its problems, what stops the game (red) before what is
/// worth a look (yellow), the first three.
fn hero_rows(rows: Vec<StatusRow>) -> Vec<StatusRow> {
    let mut rows: Vec<StatusRow> = rows.into_iter().filter(|r| r.dot != Dot::Good).collect();
    rows.sort_by_key(|r| r.dot != Dot::Bad);
    rows.truncate(3);
    rows
}

/// The pages' ids of the launcher before 1.8.5 (`last_tab` in `launcher.ini`), as the page now
/// holding each.
pub(super) fn page_of_old(id: &str) -> Option<&'static str> {
    Some(match id {
        "game" => "home",
        "display" | "quality" => "graphics",
        "controls" => "controls",
        "options" | "mods" => "game_mods",
        "advanced" | "tools" => "support",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_old_page_opens_the_page_that_holds_it_now() {
        for old in ["game", "display", "quality", "controls", "options", "advanced", "mods", "tools"] {
            let new = page_of_old(old).expect(old);
            assert!(PAGES.iter().any(|p| p.0 == new), "{old} -> {new}");
        }
        assert_eq!(page_of_old("graphics"), None);
    }

    /// UX-1: Home's block lists what stops the game before what is worth a look, three at most,
    /// nothing that is fine.
    #[test]
    fn homes_block_lists_the_blocking_problems_first() {
        let row = |key: &'static str, dot: Dot| StatusRow { key, dot, value: String::new(), tip: String::new(), fix: None };
        let rows = vec![
            row("st_layer", Dot::Good),
            row("st_fsr", Dot::Warn),
            row("st_agility", Dot::Bad),
            row("st_xess", Dot::Warn),
            row("st_game", Dot::Bad),
            row("st_cache", Dot::Good),
        ];
        let keys: Vec<&str> = hero_rows(rows).iter().map(|r| r.key).collect();
        assert_eq!(keys, ["st_agility", "st_game", "st_fsr"]);
        assert!(hero_rows(vec![row("st_layer", Dot::Good)]).is_empty());
    }

    #[test]
    fn lists_of_number_steps_become_sliders() {
        let list = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<String>>();
        // A field of view: the default, then 80 to 120 in fives.
        assert_eq!(slider_steps(&list(&["default", "80", "85", "90", "95", "100"])), Some(vec![1, 2, 3, 4, 5]));
        assert_eq!(slider_steps(&list(&["0.5", "0.75", "1", "1.25"])), Some(vec![0, 1, 2, 3]));
        // Percentages (the crowd and traffic): their default, then 25 to 100 %.
        assert_eq!(slider_steps(&list(&["default", "25%", "50%", "75%", "100%"])), Some(vec![1, 2, 3, 4]));
        // Too few numbers, words among them, or out of order: a list.
        assert_eq!(slider_steps(&list(&["default", "30", "60", "120"])), None);
        assert_eq!(slider_steps(&list(&["off", "on", "1", "2", "3", "4"])), None);
        assert_eq!(slider_steps(&list(&["80", "100", "90", "110"])), None);
        assert_eq!(slider_steps(&list(&["windowed", "borderless"])), None);
    }
}
