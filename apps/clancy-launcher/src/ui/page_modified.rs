//! Modified settings viewer and filter: compares current launcher and F10 game options
//! against factory defaults or the last applied preset, with per-item navigation and revert.

use super::*;
use crate::baseline::{SettingKind, USER_SETTINGS, launcher_default};

enum ItemTarget {
    Launcher(&'static str),
    Game(options::Opt),
}

struct ModifiedItem {
    category: &'static str,
    page: &'static str,
    title: String,
    base_value: String,
    base_label: String,
    cur_label: String,
    target: ItemTarget,
}

impl App {
    /// Captures all user-facing launcher settings and current game INI key-values as the new preset baseline.
    pub(super) fn record_preset_baseline(&mut self, name_key: &str) {
        let mut game = std::collections::BTreeMap::new();
        if let Some(layer) = &self.root.layer
            && let Some(files) = options::Files::of(layer, self.s.get("game_dir"))
        {
            for file in [&files.settings, &files.menu, &files.controls] {
                let text = options::read_text(file);
                for line in text.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') || trimmed.starts_with('[') {
                        continue;
                    }
                    if let Some((k, v)) = trimmed.split_once('=') {
                        let k = k.trim();
                        if !k.is_empty() {
                            game.insert(k.to_owned(), v.trim().to_owned());
                        }
                    }
                }
            }
        }
        let base = crate::baseline::PresetBaseline::capture(name_key, &self.s, game);
        let _ = base.save(&crate::baseline::path(&self.root));
        self.preset_baseline = Some(base);
        self.modified_use_preset = true;
    }

    fn format_launcher_value(&self, key: &str, kind: SettingKind, value: &str) -> String {
        match kind {
            SettingKind::Picker => self.label_of(key, value),
            SettingKind::Toggle => self.t(if value == "on" { "on" } else { "off" }).to_owned(),
            SettingKind::FrameRate => format!("{value} FPS"),
            SettingKind::Exposure => {
                if value == "0" || value == "0.0" {
                    self.num("0.0")
                } else {
                    self.num(value)
                }
            }
            SettingKind::Text => {
                if value.trim().is_empty() {
                    "—".to_owned()
                } else {
                    value.to_owned()
                }
            }
        }
    }

    fn modified_items(&self) -> Vec<ModifiedItem> {
        let preset = if self.modified_use_preset { self.preset_baseline.as_ref() } else { None };
        let mut out = Vec::new();
        for m in USER_SETTINGS {
            let cur = self.s.get(m.key);
            let base = preset.and_then(|p| p.launcher.get(m.key).map(String::as_str)).unwrap_or_else(|| launcher_default(m.key));
            if cur != base {
                out.push(ModifiedItem {
                    category: m.page,
                    page: m.page,
                    title: self.t(m.title_key).to_owned(),
                    base_value: base.to_owned(),
                    base_label: self.format_launcher_value(m.key, m.kind, base),
                    cur_label: self.format_launcher_value(m.key, m.kind, cur),
                    target: ItemTarget::Launcher(m.key),
                });
            }
        }
        if let Some((lang, Some(cat))) = &self.opts.cat
            && *lang == self.lang
        {
            let managed = options::managed(&self.s);
            for tab in &cat.tabs {
                let is_ctrl = tab.id == "look.tab.controls";
                let page = if is_ctrl { "controls" } else { "graphics" };
                for section in &tab.sections {
                    for opt in &section.opts {
                        if managed.contains(&opt.key.as_str()) {
                            continue;
                        }
                        let cur = self.opts.values.get(opt);
                        let base = preset.and_then(|p| p.game.get(&opt.key).map(String::as_str)).unwrap_or(opt.default.as_str());
                        if cur != base {
                            let title = match opt.key.as_str() {
                                "object_detail_distance" => self.t("dist_render").to_owned(),
                                "grass_lod" => self.t("dist_grass").to_owned(),
                                "texture_distance_all" => self.t("dist_textures").to_owned(),
                                "crowd_density" => self.t("dens_crowd").to_owned(),
                                "traffic_density" => self.t("dens_traffic").to_owned(),
                                _ => opt.name.clone(),
                            };
                            let label_for = |val: &str| {
                                opt.values
                                    .iter()
                                    .find(|(k, _)| k == val)
                                    .map_or_else(|| self.num(val), |(_, shown)| shown.clone())
                            };
                            out.push(ModifiedItem {
                                category: "game_options",
                                page,
                                title,
                                base_value: base.to_owned(),
                                base_label: label_for(base),
                                cur_label: label_for(cur),
                                target: ItemTarget::Game(opt.clone()),
                            });
                        }
                    }
                }
            }
        }
        out
    }

    /// Compact pill button shown in the Home hero and on every page header to toggle the modified-settings view.
    pub(super) fn modified_pill(&mut self, ui: &mut egui::Ui) {
        let count = self.modified_items().len();
        let label = if count > 0 { fmt(self.t("mod_btn_n"), &[&count.to_string()]) } else { self.t("mod_btn").to_owned() };
        let active = self.show_modified;
        let fill = if active { c::ACCENT } else { c::FIELD };
        let stroke = if active {
            Stroke::NONE
        } else if count > 0 {
            Stroke::new(1.0, c::ACCENT)
        } else {
            Stroke::new(1.0, c::FIELD_LINE)
        };
        let color = if active {
            c::WHITE
        } else if count > 0 {
            c::TEXT
        } else {
            c::SUB
        };
        let b = egui::Button::new(RichText::new(label).font(strong()).color(color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(0.0, 34.0));
        if ui.add(b).clicked() {
            self.show_modified = !self.show_modified;
        }
    }

    pub(super) fn page_modified(&mut self, ui: &mut egui::Ui) {
        let _ = self.options_ready(ui);
        let title = self.t("mod_title").to_owned();
        let sub = self.t("mod_sub").to_owned();
        let back_label = self.t("mod_back").to_owned();
        let mut close_view = false;
        egui::Sides::new().shrink_left().spacing(16.0).show(
            ui,
            |ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).font(FontId::new(pt(22.0), egui::FontFamily::Name("cond".into()))).color(c::TEXT));
                    ui.label(RichText::new(sub).font(desc()).color(c::SUB));
                });
            },
            |ui| {
                if button(ui, &back_label, false, 0.0, 34.0).clicked() {
                    close_view = true;
                }
            },
        );
        if close_view {
            self.show_modified = false;
            return;
        }
        ui.add_space(12.0);

        // Baseline selector: factory defaults vs last applied preset.
        ui.horizontal_wrapped(|ui| {
            let def_sel = !self.modified_use_preset || self.preset_baseline.is_none();
            let b_def = egui::Button::new(RichText::new(self.t("mod_cmp_default")).font(strong()).color(if def_sel { c::WHITE } else { c::SUB }))
                .fill(if def_sel { c::ACCENT } else { c::FIELD })
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(8))
                .min_size(vec2(0.0, 30.0));
            if ui.add(b_def).clicked() {
                self.modified_use_preset = false;
            }
            if let Some(base) = &self.preset_baseline {
                let preset_sel = self.modified_use_preset;
                let preset_label = fmt(self.t("mod_cmp_preset"), &[self.t(&base.name_key)]);
                let b_pre = egui::Button::new(RichText::new(preset_label).font(strong()).color(if preset_sel { c::WHITE } else { c::SUB }))
                    .fill(if preset_sel { c::ACCENT } else { c::FIELD })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(vec2(0.0, 30.0));
                if ui.add(b_pre).clicked() {
                    self.modified_use_preset = true;
                }
            } else {
                ui.label(RichText::new(self.t("mod_no_preset")).font(desc()).color(c::DIM));
            }
        });

        let items = self.modified_items();
        let cats: [(&str, &str); 6] = [
            ("home", "tab_home"),
            ("graphics", "tab_graphics"),
            ("controls", "tab_controls"),
            ("game_mods", "tab_game_mods"),
            ("support", "tab_support"),
            ("game_options", "mod_cat_game"),
        ];
        let used_cats: Vec<(&str, &str)> = cats.iter().copied().filter(|(id, _)| items.iter().any(|it| it.category == *id)).collect();
        if !self.modified_filter.is_empty() && !used_cats.iter().any(|(id, _)| *id == self.modified_filter) {
            self.modified_filter.clear();
        }
        if used_cats.len() > 1 || !self.modified_filter.is_empty() {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let all_sel = self.modified_filter.is_empty();
                let b_all = egui::Button::new(RichText::new(self.t("mod_all")).font(small()).color(if all_sel { c::WHITE } else { c::SUB }))
                    .fill(if all_sel { c::ACCENT } else { c::FIELD })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(vec2(0.0, 26.0));
                if ui.add(b_all).clicked() {
                    self.modified_filter.clear();
                }
                for (id, tkey) in used_cats {
                    let sel = self.modified_filter == id;
                    let b = egui::Button::new(RichText::new(self.t(tkey)).font(small()).color(if sel { c::WHITE } else { c::SUB }))
                        .fill(if sel { c::ACCENT } else { c::FIELD })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(7))
                        .min_size(vec2(0.0, 26.0));
                    if ui.add(b).clicked() {
                        self.modified_filter = id.to_owned();
                    }
                }
            });
        }

        ui.add_space(10.0);
        let filtered: Vec<ModifiedItem> = items
            .into_iter()
            .filter(|it| self.modified_filter.is_empty() || it.category == self.modified_filter)
            .collect();

        if filtered.is_empty() {
            banner(ui, self.t("mod_empty"), false);
            return;
        }

        let goto_label = self.t("mod_goto").to_owned();
        let revert_label = self.t("mod_revert").to_owned();
        let mut jump_to: Option<&'static str> = None;
        let mut revert_action: Option<(ItemTarget, String)> = None;

        for item in filtered {
            let cat_key = cats.iter().find(|(id, _)| *id == item.category).map_or("tab_home", |(_, k)| *k);
            let cat_name = self.t(cat_key).to_owned();
            let r = egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 11)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Sides::new().shrink_left().spacing(16.0).show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&item.title).font(title_font()).color(c::TEXT));
                                ui.label(RichText::new(format!("·  {cat_name}")).font(small()).color(c::DIM));
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&item.base_label).font(desc()).color(c::SUB));
                                ui.label(RichText::new("  \u{2192}  ").font(desc()).color(c::DIM));
                                ui.label(RichText::new(&item.cur_label).font(strong()).color(c::ACCENT));
                            });
                        });
                    },
                    |ui| {
                        ui.horizontal(|ui| {
                            if button(ui, &goto_label, false, 0.0, 30.0).clicked() {
                                jump_to = Some(item.page);
                            }
                            if button(ui, &revert_label, false, 0.0, 30.0).clicked() {
                                revert_action = Some((item.target, item.base_value));
                            }
                        });
                    },
                );
            });
            let rect = r.response.rect;
            ui.painter().hline(rect.x_range(), rect.bottom() + 0.5, Stroke::new(1.0, c::LINE));
        }

        if let Some(page) = jump_to {
            if let Some(idx) = PAGES.iter().position(|p| p.0 == page) {
                self.page = idx;
            }
            self.show_modified = false;
        }
        if let Some((target, base_val)) = revert_action {
            match target {
                ItemTarget::Launcher(key) => {
                    let was_ultra = key == "quality_ultra" && self.s.on("quality_ultra");
                    self.s.set(key, &base_val);
                    if was_ultra
                        && !self.s.on("quality_ultra")
                        && let Some(layer) = &self.root.layer
                        && let Err(e) = play::ultra_off(layer, self.s.get("game_dir"))
                    {
                        self.say(format!("{}: {e}", self.t("opt_not_written")), Kind::Warning);
                    }
                }
                ItemTarget::Game(opt) => {
                    if let Some(files) = self.opts.files.clone() {
                        let not_written = self.t("opt_not_written");
                        self.opts.error = options::write(&files, &mut self.opts.values, &opt, &base_val)
                            .err()
                            .map(|e| format!("{not_written}: {e}"));
                    }
                }
            }
        }
    }
}
