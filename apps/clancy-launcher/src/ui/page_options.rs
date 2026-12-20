//! The Game options page (the F10 catalogue).

use super::*;

/// The tab of F10's catalogue that holds the controls (shown on the Controls page).
pub(super) const CONTROLS_TAB: &str = "look.tab.controls";

/// Whether an option of F10 is a row of the game options (not one the launcher's own pages choose,
/// `managed`, nor the distances and the crowd, which Graphics draws as rows of their own).
pub(super) fn shown_in_f10(managed: &[&str], o: &options::Opt) -> bool {
    !managed.contains(&o.key.as_str()) && !options::DISTANCES.contains(&o.key.as_str()) && !options::POPULATION.contains(&o.key.as_str())
}

impl App {
    /// F10's catalogue, asked of `clancy.exe` once a language (in the launcher's language, on a
    /// thread of its own) and taken when it comes: the pages that show it ask for it as they are
    /// drawn, and the search as it opens, so that its options are found before those pages were.
    pub(super) fn load_catalog(&mut self) {
        let Some(layer) = self.root.layer.clone() else { return };
        let lang = self.lang;
        let o = &mut self.opts;
        if let Some((l, rx)) = &o.rx
            && let Ok(cat) = rx.try_recv()
        {
            o.cat = Some((*l, cat));
            o.rx = None;
            o.read = None;
        }
        if o.cat.as_ref().is_none_or(|(l, _)| *l != lang) && o.rx.as_ref().is_none_or(|(l, _)| *l != lang) {
            let (tx, rx) = channel();
            let code = lang.code();
            let asked = layer;
            std::thread::spawn(move || {
                let _ = tx.send(options::load(&asked, code));
            });
            o.rx = Some((lang, rx));
        }
    }

    /// GAME OPTIONS: the options of the menu over the game (F10) that the other pages do not
    /// choose, by F10's tabs; a change written to F10's file at once ([`options`]).
    /// The game options' catalog (in the launcher's language, loaded on a thread) and the files
    /// they are in, their values read again each second; `Err` with the text to show instead
    /// (`None` while it loads).
    fn options_ready(&mut self, ui: &egui::Ui) -> Result<(options::Catalog, options::Files), Option<&'static str>> {
        let Some(layer) = self.root.layer.clone() else { return Err(Some("opt_no_layer")) };
        let lang = self.lang;
        self.load_catalog();
        let o = &mut self.opts;
        let cat = match &o.cat {
            Some((l, Some(cat))) if *l == lang => cat.clone(),
            Some((l, None)) if *l == lang => return Err(Some("opt_unavailable")),
            _ => {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                return Err(None);
            }
        };
        let Some(files) = options::Files::of(&layer, self.s.get("game_dir")) else { return Err(Some("opt_no_game")) };
        let o = &mut self.opts;
        if o.files.as_ref() != Some(&files) || o.read.is_none_or(|t| t.elapsed().as_secs_f32() >= 1.0) {
            o.values = options::Values::read(&cat, &files);
            o.files = Some(files.clone());
            o.read = Some(std::time::Instant::now());
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        Ok((cat, files))
    }

    /// One game option as a row: a slider for steps of a number, else a list; written at once.
    /// `title` and `note` (a line, and the rest of it for the tip) in place of the catalog's own
    /// where given. The catalogue's help is shown by its first sentence, the whole in the tip.
    fn option_row(&mut self, ui: &mut egui::Ui, files: &options::Files, opt: &options::Opt, title: Option<&str>, note: Option<(&str, &str)>) {
        let values: Vec<String> = opt.values.iter().map(|v| v.0.clone()).collect();
        let labels: Vec<String> = opt.values.iter().map(|v| v.1.clone()).collect();
        let mut cur = self.opts.values.get(opt).to_owned();
        let (note, more) = match note {
            Some((note, more)) => (note.to_owned(), more.to_owned()),
            None => option_note(&opt.help, (opt.when == options::When::Start).then(|| self.t("opt_next_start"))),
        };
        let mut changed = false;
        // A list that is steps of one number (a field of view, a scale, a budget) is a slider.
        let steps = slider_steps(&values);
        let default_word = self.t("b_default");
        card_help(ui, title.unwrap_or(&opt.name), Help { note: &note, more: &more, link: None }, None, |ui| {
            changed = match &steps {
                Some(steps) => step_slider(ui, &values, &labels, steps, &mut cur, default_word),
                None => picker(ui, &format!("opt_{}", opt.key), &values, &labels, &mut cur, 250.0),
            };
        });
        if changed {
            let not_written = self.t("opt_not_written");
            let o = &mut self.opts;
            o.error = options::write(files, &mut o.values, opt, &cur).err().map(|e| format!("{not_written}: {e}"));
        }
    }

    /// The game's own options (F10's) at the end of a page (1.9: they were a page of their own):
    /// on Graphics every tab of F10 but its Controls, by F10's tabs; on Controls (`controls`)
    /// that tab's options alone.
    pub(super) fn game_options(&mut self, ui: &mut egui::Ui, controls: bool) {
        let (cat, files) = match self.options_ready(ui) {
            Ok(ready) => ready,
            Err(Some(key)) => {
                if !controls {
                    head(ui, self.t("grp_game_options"), false);
                    banner(ui, self.t(key), true);
                }
                return;
            }
            Err(None) => return,
        };
        let not_written = self.t("opt_not_written");
        let is_controls = |t: &options::Tab| t.id == CONTROLS_TAB;
        let mine: Vec<usize> = (0..cat.tabs.len()).filter(|&n| is_controls(&cat.tabs[n]) == controls).collect();
        let Some(&first_tab) = mine.first() else { return };
        let managed = options::managed(&self.s);
        let shows = |o: &options::Opt| shown_in_f10(&managed, o);
        // Controls: one tab, no buttons; a tab with nothing left to show is not offered.
        let mine: Vec<usize> = mine.into_iter().filter(|&n| cat.tabs[n].sections.iter().any(|s| s.opts.iter().any(&shows))).collect();
        if mine.is_empty() {
            return;
        }
        let at = if controls {
            mine[0]
        } else if mine.contains(&self.opts.tab) {
            self.opts.tab
        } else {
            mine.first().copied().unwrap_or(first_tab)
        };
        head(ui, self.t(if controls { "grp_game_controls" } else { "grp_game_options" }), false);
        // Standing words, not states: the section's notes (D3; boxes are for what is true now).
        self.foot(ui, "opt_intro");
        if !controls {
            // The game's own graphics options are tuned by it for the console; a change can show
            // wrong pictures on the PC.
            self.foot(ui, "opt_keep_default");
            self.opts.tab = at;
        }
        // F10's tabs, as buttons that wrap.
        ui.add_space(4.0);
        if !controls {
            ui.horizontal_wrapped(|ui| {
                for &n in &mine {
                    let tab = &cat.tabs[n];
                    let sel = self.opts.tab == n;
                    let b = egui::Button::new(RichText::new(&tab.name).font(strong()).color(if sel { c::WHITE } else { c::SUB }))
                        // Small white words: the red that keeps them readable (4.97:1).
                        .fill(if sel { c::ACCENT_SMALL } else { c::FIELD })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(vec2(0.0, 30.0));
                    if ui.add(b).clicked() {
                        self.opts.tab = n;
                    }
                }
            });
        }
        ui.add_space(6.0);
        let tab = &cat.tabs[if controls { at } else { self.opts.tab }];
        if tab.untested() {
            banner(ui, self.t("opt_untested"), true);
        }
        if let Some(e) = &self.opts.error {
            banner(ui, e, true);
        }
        let mut shown: Vec<&options::Opt> = Vec::new();
        for section in &tab.sections {
            let opts: Vec<&options::Opt> = section.opts.iter().filter(|o| shows(o)).collect();
            if opts.is_empty() {
                continue;
            }
            // F10's sections as smaller titles under the page's own heading.
            ui.add_space(6.0);
            ui.label(RichText::new(section.title.to_uppercase()).font(desc()).color(c::SUB));
            ui.add_space(2.0);
            for opt in opts {
                self.option_row(ui, &files, opt, None, None);
                shown.push(opt);
            }
        }
        if shown.is_empty() {
            return;
        }
        ui.add_space(8.0);
        if button(ui, self.t("opt_reset"), false, 0.0, 30.0).on_hover_text(self.t("opt_reset_tip")).clicked() {
            let o = &mut self.opts;
            o.error = None;
            for opt in shown {
                if o.values.get(opt) != opt.default
                    && let Err(e) = options::write(&files, &mut o.values, opt, &opt.default)
                {
                    o.error = Some(format!("{not_written}: {e}"));
                }
            }
        }
    }


    /// Graphics' distance sliders: the game's own options, live while it runs.
    pub(super) fn distances(&mut self, ui: &mut egui::Ui) {
        let Ok((cat, files)) = self.options_ready(ui) else { return };
        let all: Vec<&options::Opt> = cat.tabs.iter().flat_map(|t| &t.sections).flat_map(|s| &s.opts).collect();
        let found: Vec<&options::Opt> = options::DISTANCES.iter().filter_map(|k| all.iter().find(|o| o.key == *k).copied()).collect();
        let people: Vec<&options::Opt> = options::POPULATION.iter().filter_map(|k| all.iter().find(|o| o.key == *k).copied()).collect();
        if found.is_empty() && people.is_empty() {
            return;
        }
        head(ui, self.t("grp_distance"), false);
        for opt in found {
            let (title, note) = match opt.key.as_str() {
                "object_detail_distance" => (Some("dist_render"), Some("dist_render_note")),
                "grass_lod" => (Some("dist_grass"), Some("dist_grass_note")),
                "texture_distance_all" => (Some("dist_textures"), Some("dist_textures_note")),
                _ => (None, None),
            };
            let note = note.map(|k| (self.t(k), self.more_of(k)));
            self.option_row(ui, &files, opt, title.map(|k| self.t(k)), note);
        }
        // The crowd and traffic (the layer's own options, live while the game runs).
        if !people.is_empty() {
            head(ui, self.t("grp_population"), false);
            for opt in people {
                let (title, note) = match opt.key.as_str() {
                    "crowd_density" => ("dens_crowd", "dens_crowd_note"),
                    _ => ("dens_traffic", "dens_traffic_note"),
                };
                self.option_row(ui, &files, opt, Some(self.t(title)), Some((self.t(note), self.more_of(note))));
            }
        }
        if let Some(e) = &self.opts.error {
            banner(ui, e, true);
        }
    }
}
