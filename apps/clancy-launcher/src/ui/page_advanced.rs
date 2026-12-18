//! The Advanced page.

use super::*;

impl App {
    pub(super) fn page_advanced(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("grp_debug"), false);
        self.toggle_card(ui, "perf_panel", "perf", "perf_note", true);
        self.toggle_card(ui, "metrics", "metrics", "metrics_note", true);
        head(ui, self.t("grp_audio"), false);
        self.picker_card(ui, "audio_lock", "audio_lock", "audio_lock_note", true);
        head(ui, self.t("grp_weather"), false);
        self.toggle_card(ui, "weather_fix", "weather", "weather_note", true);
        head(ui, self.t("grp_rt"), false);
        // A card the layer uses no micromaps on: the switch grey and off, saying why; what was
        // chosen stays saved. Not told without the Agility SDK, whose runtime reports the tier.
        if self.hw.as_ref().is_some_and(|h| h.omm == Some(false)) && play::has_agility(self.root.layer.as_ref()) {
            na_row(ui, self.t("rt_omm"), self.t("rt_omm_no"));
        } else {
            self.toggle_card(ui, "rt_omm", "rt_omm", "rt_omm_note", true);
        }
        head(ui, self.t("grp_pipelines"), false);
        // Off and greyed out on a card under 10 GB: over a gigabyte more of its memory.
        let small = self.hw.as_ref().is_some_and(system::holds_few_pipelines);
        if small {
            self.s.set("pipelines_all", "off");
        }
        // Not for this card: one line saying why.
        if small {
            na_row(ui, self.t("all_pipes"), self.t("all_pipes_small"));
        } else {
            self.toggle_card(ui, "pipelines_all", "all_pipes", "all_pipes_note", true);
        }
        self.picker_card(ui, "pipeline_wait", "wait", "wait_note", true);
        head(ui, self.t("grp_cpu"), false);
        self.toggle_card(ui, "priority", "prio", "prio_note", true);
        self.toggle_card(ui, "mmcss", "mmcss", "mmcss_note", true);
        head(ui, self.t("grp_store"), false);
        self.toggle_card(ui, "store_ultimate", "store_ultimate", "store_ultimate_note", true);
        self.toggle_card(ui, "store_vice_city", "store_vice_city", "store_vice_city_note", true);
        let mut store_owned = self.s.get("store_owned").to_owned();
        let mut store_focused = false;
        let owned = egui::Frame::new()
            .fill(c::CARD)
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(egui::Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(self.t("store_owned_title")).font(title_font()));
                ui.add(egui::Label::new(RichText::new(self.t("store_owned_note")).font(desc()).color(c::SUB)).wrap());
                ui.add_space(6.0);
                let resp = ui.add_sized(
                    vec2(ui.available_width(), 32.0),
                    egui::TextEdit::singleline(&mut store_owned)
                        .hint_text(self.t("store_owned_hint"))
                        .font(body())
                        .align(Align2::LEFT_CENTER)
                        .margin(vec2(10.0, 6.0)),
                );
                store_focused = resp.has_focus();
            });
        seek(ui, self.t("store_owned_title"), owned.response.rect, false);
        ui.add_space(4.0);
        self.s.set("store_owned", if store_focused { store_owned.as_str() } else { store_owned.trim() });
        head(ui, self.t("grp_extra"), false);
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

    /// Where the shader cache lives: Clancy's own `cache` folder by default, or one chosen (another
    /// drive with room, a faster one). Typed or picked; Default goes back to Clancy's folder.
    pub(super) fn cache_folder_card(&mut self, ui: &mut egui::Ui, bw: f32) {
        let Some(layer) = self.root.layer.clone() else { return };
        let mut dir = paths::cache_dir(&layer.home, self.s.get("cache_dir")).display().to_string();
        let (mut browse, mut default, mut typed) = (false, false, None);
        let folder_row = egui::Frame::new().fill(c::CARD).corner_radius(CornerRadius::ZERO).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            title_line(ui, RichText::new(self.t("cache_folder")).font(title_font()), self.more_of("cache_folder_note"));
            ui.add(egui::Label::new(RichText::new(self.t("cache_folder_note")).font(desc()).color(c::SUB)).wrap());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let field = ui.available_width() - 2.0 * bw - 20.0;
                let edit = ui.add_sized(vec2(field, 32.0), egui::TextEdit::singleline(&mut dir).font(body()).align(Align2::LEFT_CENTER).margin(vec2(10.0, 6.0)));
                browse = button(ui, self.t("browse"), false, bw, 32.0).clicked();
                default = button(ui, self.t("b_default"), false, bw, 32.0).clicked();
                // A typed folder counts when the field is left: no moving, as a typed path may be
                // half written.
                if edit.lost_focus() && !dir.trim().is_empty() {
                    typed = Some(PathBuf::from(dir.trim().trim_end_matches('\\')));
                }
            });
        });
        seek(ui, self.t("cache_folder"), folder_row.response.rect, false);
        ui.add_space(4.0);
        if let Some(t) = typed
            && t != paths::cache_dir(&layer.home, self.s.get("cache_dir"))
        {
            self.cache_folder_chosen(t);
        }
        if browse && self.folder_rx.is_none() {
            let (tx, rx) = channel();
            let (title, start) = (self.t("cache_folder_note").to_owned(), dir.clone());
            std::thread::spawn(move || {
                let _ = tx.send(paths::pick_folder(&title, &start, true));
            });
            self.folder_rx = Some((rx, "cache_dir"));
        }
        if default {
            self.cache_folder_chosen(layer.home.join("cache"));
        }
    }

    /// Where the title's data lives (saves, its settings): Clancy's own `data` folder by default, or
    /// one chosen, which every Clancy folder may share (a new version plays on the same saves, no
    /// import). Picked or typed; Default goes back to Clancy's folder.
    pub(super) fn data_folder_card(&mut self, ui: &mut egui::Ui, bw: f32) {
        let Some(layer) = self.root.layer.clone() else { return };
        let mut dir = layer.data.display().to_string();
        let (mut browse, mut default, mut typed) = (false, false, None);
        let folder_row = egui::Frame::new().fill(c::CARD).corner_radius(CornerRadius::ZERO).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            title_line(ui, RichText::new(self.t("data_folder")).font(title_font()), self.more_of("data_folder_note"));
            ui.add(egui::Label::new(RichText::new(self.t("data_folder_note")).font(desc()).color(c::SUB)).wrap());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let field = ui.available_width() - 2.0 * bw - 20.0;
                let edit = ui.add_sized(vec2(field, 32.0), egui::TextEdit::singleline(&mut dir).font(body()).align(Align2::LEFT_CENTER).margin(vec2(10.0, 6.0)));
                browse = button(ui, self.t("browse"), false, bw, 32.0).clicked();
                default = button(ui, self.t("b_default"), false, bw, 32.0).clicked();
                if edit.lost_focus() && !dir.trim().is_empty() {
                    typed = Some(PathBuf::from(dir.trim().trim_end_matches('\\')));
                }
            });
        });
        seek(ui, self.t("data_folder"), folder_row.response.rect, false);
        ui.add_space(4.0);
        if let Some(t) = typed
            && t != layer.data
        {
            self.data_folder_chosen(t);
        }
        if browse && self.folder_rx.is_none() {
            let (tx, rx) = channel();
            let (title, start) = (self.t("data_folder_note").to_owned(), dir.clone());
            std::thread::spawn(move || {
                let _ = tx.send(paths::pick_folder(&title, &start, true));
            });
            self.folder_rx = Some((rx, "data_dir"));
        }
        if default {
            self.data_folder_chosen(layer.home.join("data"));
        }
    }

    /// A folder chosen for the title's data ([`Self::data_folder_card`]): another Clancy folder or
    /// its `data` folder is taken as its `data` folder. Its saves are used where it has any; where
    /// it has none and these do, copying these there is offered (nothing is moved or deleted).
    pub(super) fn data_folder_chosen(&mut self, picked: PathBuf) {
        let Some(layer) = self.root.layer.clone() else { return };
        if self.game_running_here() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let id = paths::title_id(self.s.get("game_dir"));
        let to = data_of(&picked, id.as_deref());
        let from = layer.data.clone();
        if to == from {
            return;
        }
        if paths::nested(&from, &to) {
            self.say(self.t("m_data_nested"), Kind::Warning);
            return;
        }
        let own = layer.home.join("data");
        self.s.set("data_dir", if to == own { String::new() } else { to.display().to_string() });
        self.root.with_data(self.s.get("data_dir"));
        self.last_crash = None;
        let (there, newest) = services::saves_in(&to);
        let (here, _) = services::saves_in(&from);
        if there > 0 {
            let when = newest.map_or_else(String::new, |t| {
                paths::local_time(t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))
            });
            self.say(fmt(self.t("m_data_using"), &[&to.display().to_string(), &there.to_string(), &when]), Kind::Info);
        } else if here > 0 {
            let ask = fmt(self.t("m_data_copy"), &[&here.to_string(), &to.display().to_string()]);
            self.ask(ask, Kind::Question, Then::CopyData(from, to));
        } else {
            self.say(fmt(self.t("m_data_set"), &[&to.display().to_string()]), Kind::Info);
        }
    }

    /// A new folder for the shader cache: kept, and what the old one holds offered to move there
    /// (a cache left behind means every shader compiled again).
    pub(super) fn cache_folder_chosen(&mut self, to: PathBuf) {
        let Some(layer) = self.root.layer.clone() else { return };
        let from = paths::cache_dir(&layer.home, self.s.get("cache_dir"));
        if paths::nested(&from, &to) && from != to {
            self.say(self.t("m_cache_nested"), Kind::Warning);
            return;
        }
        if to == layer.home.join("cache") {
            self.s.set("cache_dir", "");
        } else {
            self.s.set("cache_dir", to.display().to_string().trim_end_matches('\\'));
        }
        self.cache_sizes = None;
        let mb = paths::folder_mb(&from);
        if from != to && mb > 0 {
            let ask = fmt(self.t("m_cache_move"), &[&mb.to_string(), &to.display().to_string()]);
            self.ask(ask, Kind::Question, Then::MoveCache(from, to));
        }
    }

}

/// The data folder a folder picked for it stands for: a Clancy folder (its `data`), a data folder
/// (holding the title's folder), the title's folder (its parent), else the folder itself (a new one).
fn data_of(picked: &std::path::Path, title: Option<&str>) -> PathBuf {
    let picked = PathBuf::from(picked.display().to_string().trim().trim_end_matches('\\'));
    let Some(title) = title else { return picked };
    if picked.join(title).is_dir() {
        picked
    } else if picked.join("data").join(title).is_dir() {
        picked.join("data")
    } else if picked.file_name().is_some_and(|n| n.eq_ignore_ascii_case(title)) {
        picked.parent().map_or(picked.clone(), std::path::Path::to_path_buf)
    } else if picked.join("bin").join("clancy.exe").is_file() {
        picked.join("data")
    } else {
        picked
    }
}

#[cfg(test)]
mod data_folder_tests {
    use super::data_of;
    use std::path::PathBuf;

    #[test]
    fn a_picked_folder_stands_for_the_data_folder_it_holds_or_is() {
        let d = std::env::temp_dir().join(format!("clancy-data-of-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let install = d.join("Clancy-1.9.1");
        std::fs::create_dir_all(install.join("data").join("7952987A").join("saves")).unwrap();
        std::fs::create_dir_all(install.join("bin")).unwrap();
        std::fs::write(install.join("bin").join("clancy.exe"), "").unwrap();
        let data = install.join("data");
        let t = Some("7952987A");
        assert_eq!(data_of(&install, t), data);
        assert_eq!(data_of(&data, t), data);
        assert_eq!(data_of(&data.join("7952987A"), t), data);
        assert_eq!(data_of(&PathBuf::from(format!("{}\\", data.display())), t), data);
        // A new empty folder: itself; an install with no data yet: its data folder.
        let empty = d.join("Saves");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(data_of(&empty, t), empty);
        let fresh = d.join("Clancy-1.9.2");
        std::fs::create_dir_all(fresh.join("bin")).unwrap();
        std::fs::write(fresh.join("bin").join("clancy.exe"), "").unwrap();
        assert_eq!(data_of(&fresh, t), fresh.join("data"));
        // No game folder chosen yet: the folder as picked.
        assert_eq!(data_of(&install, None), install);
        let _ = std::fs::remove_dir_all(&d);
    }
}
