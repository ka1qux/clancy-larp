//! Both layouts use the same section renderers, in a long page or one at a time.

use super::*;

type Section = (&'static str, fn(&mut App, &mut egui::Ui));

pub(super) struct Page {
    pub id: &'static str,
    pub label: &'static str,
    pub glyph: char,
    pub sections: &'static [Section],
}

impl Page {
    pub fn resolve(&self, key: &str) -> Section {
        self.sections.iter().copied().find(|s| s.0 == key).unwrap_or(self.sections[0])
    }
}

pub(super) const PAGES: [Page; 5] = [
    Page {
        id: "home", label: "tab_home", glyph: '\u{E80F}',
        sections: &[("grp_game", App::page_home), ("grp_status", App::status)],
    },
    Page {
        id: "graphics", label: "tab_graphics", glyph: '\u{E7F4}',
        sections: &[
            ("prof_title", App::profile_card),
            ("grp_window", App::section_window),
            ("grp_frame", App::section_frame),
            ("grp_aa", App::section_aa),
            ("grp_memory", App::section_memory),
            ("grp_ultra", App::section_ultra),
            ("grp_distance", |app, ui| app.distances(ui, false)),
            ("grp_population", |app, ui| app.distances(ui, true)),
            ("grp_game_options", |app, ui| app.game_options(ui, false)),
        ],
    },
    Page {
        id: "controls", label: "tab_controls", glyph: '\u{E962}',
        sections: &[
            ("grp_input", App::section_input),
            ("grp_keys", App::section_keys),
            ("grp_mouse", App::section_mouse),
            ("grp_pad", App::section_pad),
            ("grp_game_controls", |app, ui| app.game_options(ui, true)),
        ],
    },
    Page {
        id: "game_mods", label: "tab_game_mods", glyph: '\u{E7FC}',
        sections: &[
            ("grp_fg_tools", |app, ui| app.page_mods(ui, true)),
            ("grp_native_keys", App::native_keys_card),
            ("grp_mods", |app, ui| app.page_mods(ui, false)),
        ],
    },
    Page {
        id: "support", label: "tab_support", glyph: '\u{E90F}',
        sections: &[
            ("grp_launcher_lang", App::launcher_preferences),
            ("grp_crash", |app, ui| app.page_tools(ui, "grp_crash")),
            ("grp_files", |app, ui| app.page_tools(ui, "grp_files")),
            ("grp_cache", |app, ui| app.page_tools(ui, "grp_cache")),
            ("grp_launcher", |app, ui| app.page_tools(ui, "grp_launcher")),
            ("donors_top", App::donors_section),
            ("grp_debug", App::section_debug),
            ("grp_audio", App::section_audio),
            ("grp_weather", App::section_weather),
            ("grp_rt", App::section_rt),
            ("grp_pipelines", App::section_pipelines),
            ("grp_cpu", App::section_cpu),
            ("grp_store", App::section_store),
            ("grp_extra", App::section_extra),
        ],
    },
];

pub(super) fn initial(s: &Settings, page_arg: Option<usize>) -> (usize, &'static str) {
    let last = s.get("last_tab");
    let last = page_of_old(last).unwrap_or(last);
    let page = page_arg.filter(|&p| p < PAGES.len()).unwrap_or_else(|| PAGES.iter().position(|p| p.id == last).unwrap_or(0));
    let key = if s.on("experimental_submenus") { s.get("last_section") } else { "" };
    (page, PAGES[page].resolve(key).0)
}

impl App {
    pub(super) fn submenus(&self) -> bool {
        self.s.on("experimental_submenus")
    }

    pub(super) fn open_page(&mut self, page: usize) {
        self.open_section(PAGES[page].sections[0].0);
    }

    pub(super) fn open_section(&mut self, key: &'static str) {
        let Some(page) = PAGES.iter().position(|p| p.sections.iter().any(|s| s.0 == key)) else { return };
        self.page = page;
        self.section = key;
        self.nav_collapsed = false;
        self.reveal_section = true;
        self.key_wait = None;
        self.last_crash = None;
    }

    pub(super) fn show_page(&mut self, ui: &mut egui::Ui) {
        let page = &PAGES[self.page];
        if !self.submenus() {
            return self.classic_page(ui, page);
        }
        let (key, draw) = page.resolve(self.section);
        if key != "grp_game" {
            head(ui, self.t(page.label), true);
            page_title(ui, self.t(key), "");
        }
        if page.id == "support" && page.sections.iter().skip_while(|s| s.0 != "grp_debug").any(|s| s.0 == key) {
            banner(ui, self.t("adv_show_note"), false);
        }
        draw(self, ui);
    }

    fn classic_page(&mut self, ui: &mut egui::Ui, page: &Page) {
        let reveal = std::mem::take(&mut self.reveal_section);
        if page.id != "home" {
            page_title(ui, self.t(page.label), self.t(&format!("sub_{}", page.id)));
        }
        if page.id == "game_mods" && self.root.layer.is_none() {
            banner(ui, self.t("m_no_layer"), true);
            return;
        }
        // The long supporters list belongs below the advanced settings in classic mode.
        let sections = page.sections.iter();
        for &(key, draw) in sections.clone().filter(|s| s.0 != "donors_top").chain(sections.filter(|s| s.0 == "donors_top")) {
            if key == "grp_keys" && !play::native_keys_active(&self.s) {
                self.key_wait = None;
                continue;
            }
            if key == "grp_crash" && self.last_crash.get_or_insert_with(|| services::last_crash(self.root.layer.as_ref())).is_none() {
                continue;
            }
            let top = ui.cursor().min;
            if key == "grp_debug" {
                head(ui, self.t("tab_advanced"), false);
                banner(ui, self.t("adv_show_note"), false);
            }
            // Home and Profile bring their own headings. Catalogue sections only
            // add a heading after checking that the game supplies those options.
            if !matches!(key, "grp_game" | "prof_title" | "grp_distance" | "grp_population" | "grp_game_options" | "grp_game_controls") {
                head(ui, self.t(key), key == page.sections[0].0 || key == "grp_window");
            }
            ui.push_id(key, |ui| draw(self, ui));
            if reveal && key == self.section {
                let anchor = if key == page.sections[0].0 { ui.min_rect().min } else { top };
                ui.scroll_to_rect(Rect::from_min_size(anchor, vec2(1.0, 1.0)), Some(Align::Min));
            }
        }
    }

    pub(super) fn page_home(&mut self, ui: &mut egui::Ui) {
        self.hero(ui);
        ui.add_space(6.0);
        if let Some(hw) = self.hw.as_ref().filter(|h| h.unsupported) {
            banner(ui, &fmt(self.t("m_gpu_unsupported"), &[&hw.gpu]), true);
        }
        self.page_game(ui);
    }

    /// Home's top: the brand's block, charcoal going into deep red, the mark faded behind, with
    /// the state, the version, the PC's facts and the shortcuts.
    fn hero(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let top = ui.cursor().top();
        // The block's place in the paint order, before what is laid out on it.
        let back = ui.painter().add(egui::Shape::Noop);
        let inner = egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 28, top: 24, bottom: 22 }).show(ui, |ui| {
            ui.set_width(width - 56.0);
            let ok = self.ok();
            let title = if ok { self.t("hero_ready") } else { self.t("hero_missing") };
            ui.label(RichText::new(title.to_uppercase()).font(cond(24.0)).color(c::TEXT));
            let sub = match &self.check {
                Check::New(r) => fmt(self.t("upd_banner"), &[&r.version_text()]),
                _ => fmt(self.t("hero_sub"), &[&self.root.version]),
            };
            ui.label(RichText::new(sub).font(desc()).color(if matches!(self.check, Check::New(_)) { c::ACCENT } else { c::SUB }));
            ui.add_space(14.0);
            self.facts(ui);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let busy = self.preparing.is_some() || self.task.is_some();
                if ui.add_enabled_ui(!busy, |ui| button(ui, self.t("t_prepare"), false, 0.0, 34.0)).inner.on_hover_text(self.t("t_prepare_note")).clicked() {
                    self.prepare_shaders();
                }
                if button(ui, self.t("tab_support"), false, 0.0, 34.0).clicked() {
                    self.open_section("grp_launcher_lang");
                }
            });
        });
        // Behind what was laid out: the block and the mark.
        let rect = Rect::from_min_max(pos2(ui.min_rect().left(), top), pos2(ui.min_rect().left() + width, inner.response.rect.bottom()));
        let mut shapes = Vec::new();
        let mut mesh = egui::Mesh::default();
        let (left, right) = (Color32::from_rgb(0x34, 0x10, 0x14), Color32::from_rgb(0x1A, 0x18, 0x1B));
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

    /// The PC's facts, a line of them each behind a dot.
    fn facts(&mut self, ui: &mut egui::Ui) {
        let mut facts: Vec<(Color32, String)> = Vec::new();
        if let Some(hw) = &self.hw {
            facts.push((c::GOOD, format!("{}  \u{00B7}  {:.0} GB", hw.gpu, hw.vram_gb)));
            facts.push((c::GOOD, format!("{:.0} GB RAM", hw.ram_gb)));
            facts.push((c::SUB, format!("{}x{}  {} Hz", hw.screen_w, hw.screen_h, hw.hz)));
            if let Some(d) = &hw.driver {
                let old = d.age_days() > system::DRIVER_OLD_DAYS;
                facts.push((if old { c::WARN } else { c::GOOD }, format!("{} {}", self.t("hero_driver"), d.month_year())));
            }
        }
        facts.push((c::SUB, self.label_of("console", self.s.get("console"))));
        // One wrapping line: each fact a coloured dot and its words, kept together.
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = ui.available_width();
        for (n, (dot, f)) in facts.iter().enumerate() {
            let gap = if n == 0 { "" } else { "      " };
            job.append(&format!("{gap}\u{25CF} "), 0.0, egui::TextFormat { font_id: small(), color: *dot, ..Default::default() });
            job.append(&f.replace(' ', "\u{00A0}"), 0.0, egui::TextFormat { font_id: small(), color: c::SUB, ..Default::default() });
        }
        ui.label(job);
        ui.add_space(10.0);
    }

    /// Support's top supporters: rank, name, message and amount, then the way to support the
    /// project.
    fn donors_section(&mut self, ui: &mut egui::Ui) {
        ui.vertical(|ui| {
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
                            let ink = if n < 3 { Color32::from_rgb(0x1A, 0x18, 0x1B) } else { c::TEXT };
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
                if button(ui, self.t("b_donate"), true, 0.0, 34.0).clicked() {
                    paths::open(paths::DONATE_URL);
                }
                ui.add_space(8.0);
                ui.label(RichText::new(self.t("donors_note")).font(desc()).color(c::SUB));
            });
        });
    }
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
    fn settings_restore_only_a_section_of_the_selected_menu() {
        let mut saved = Settings::parse("last_tab = support\nlast_section = grp_cache");
        assert!(!saved.on("experimental_submenus"));
        assert_eq!(initial(&saved, None), (4, "grp_launcher_lang"));
        saved.set("experimental_submenus", "on");
        let restored = Settings::parse(&saved.text());
        assert_eq!(initial(&restored, None), (4, "grp_cache"));
        assert_eq!(initial(&restored, Some(0)), (0, "grp_game"));
        assert_eq!(initial(&Settings::parse("last_tab = tools"), None), (4, "grp_launcher_lang"));
    }

    #[test]
    fn navigation_has_unique_translated_sections_and_safe_defaults() {
        let mut keys = std::collections::HashSet::new();
        for page in &PAGES {
            assert_eq!(page.resolve("").0, page.sections[0].0);
            assert_eq!(page.resolve("unknown").0, page.sections[0].0);
            for &(key, _) in page.sections {
                assert!(keys.insert(key), "duplicate section {key}");
                assert_eq!(page.resolve(key).0, key);
                for lang in Lang::ALL {
                    assert_ne!(text(lang, key), key);
                }
            }
        }
        assert_eq!(keys.len(), 33);
    }

    #[test]
    fn classic_groups_settings_and_submenus_isolate_them() {
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx);
        let mut app = App::new(Root::at(Path::new("missing-clancy-install")), Some("pt".into()), Some(4));
        let render = |app: &mut App| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.show_page(ui));
            });
            output.textures_delta.clear();
            output.shapes.iter().filter_map(|item| match &item.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            }).collect::<Vec<_>>()
        };
        assert!(!app.submenus());
        let classic = render(&mut app);
        assert!(classic.contains(&app.t("submenus").to_owned()));
        assert!(classic.contains(&app.t("grp_files").to_uppercase()));
        app.s.set("experimental_submenus", "on");
        let experimental = render(&mut app);
        assert!(experimental.contains(&app.t("submenus").to_owned()));
        assert!(!experimental.contains(&app.t("grp_files").to_uppercase()));
        app.s.set("experimental_submenus", "off");
        for page in 0..PAGES.len() {
            app.open_page(page);
            assert!(!render(&mut app).is_empty());
        }
    }

    #[test]
    fn sidebar_and_sections_render_at_minimum_size_without_game_files() {
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx);
        let mut app = App::new(Root::at(Path::new("missing-clancy-install")), Some("pt".into()), None);
        app.s.set("experimental_submenus", "on");
        app.donors.0 = vec![donors::Donor { name: "Test".into(), cents: 100, message: String::new() }; 3];
        for (n, page) in PAGES.iter().enumerate() {
            for &(key, _) in page.sections {
                app.open_section(key);
                assert_eq!(app.page, n);
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 540.0))),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    egui::Panel::left("nav").exact_size(224.0).frame(egui::Frame::new()).show(ui, |ui| app.nav(ui));
                    egui::CentralPanel::default().show(ui, |ui| app.show_page(ui));
                });
                output.textures_delta.clear();
                assert!(output.shapes.iter().any(|item| {
                    matches!(&item.shape, egui::Shape::Text(t) if t.galley.text() == "TOP APOIADORES"
                        && item.clip_rect.contains(t.pos + t.galley.size() * 0.5))
                }), "supporters hidden on {key}");
                assert_eq!(app.section, key);
            }
        }
    }

    #[test]
    fn support_submenu_opens_individual_pages_and_collapses() {
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx);
        let mut app = App::new(Root::at(Path::new("missing-clancy-install")), Some("pt".into()), Some(0));
        app.s.set("experimental_submenus", "on");
        let frame = |app: &mut App, events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(760.0, 540.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::Panel::left("nav").exact_size(224.0).frame(egui::Frame::new()).show(ui, |ui| app.nav(ui));
            });
            output.textures_delta.clear();
            output
        };
        let click = |app: &mut App, label: &str| {
            let output = frame(app, vec![]);
            let pos = output.shapes.iter().find_map(|item| {
                if let egui::Shape::Text(t) = &item.shape && t.galley.text() == label {
                    let center = t.pos + t.galley.size() * 0.5;
                    return item.clip_rect.contains(center).then_some(center);
                }
                None
            }).unwrap_or_else(|| panic!("not visible: {label}"));
            for pressed in [true, false] {
                frame(app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
                }]);
            }
        };
        click(&mut app, "Suporte");
        assert_eq!(app.section, "grp_launcher_lang");
        click(&mut app, "Último crash");
        assert_eq!(app.section, "grp_crash");
        click(&mut app, "Logs e arquivos");
        assert_eq!(app.section, "grp_files");
        click(&mut app, "Suporte");
        assert!(app.nav_collapsed);
        click(&mut app, "Suporte");
        assert!(!app.nav_collapsed);
        assert_eq!(app.section, "grp_files");
    }

    #[test]
    fn every_old_page_opens_the_page_that_holds_it_now() {
        for old in ["game", "display", "quality", "controls", "options", "advanced", "mods", "tools"] {
            let new = page_of_old(old).expect(old);
            assert!(PAGES.iter().any(|p| p.id == new), "{old} -> {new}");
        }
        assert_eq!(page_of_old("graphics"), None);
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
