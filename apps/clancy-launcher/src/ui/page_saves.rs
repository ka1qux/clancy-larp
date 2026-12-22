//! The Saves page: the saves, their copies, their folder, those of another console, and the weather
//! fix (which changes what a save keeps).

use super::*;

impl App {
    pub(super) fn page_saves(&mut self, ui: &mut egui::Ui) {
        self.saves_group(ui);
        head(ui, self.t("grp_weather"), false);
        self.toggle_card(ui, "weather_fix", "weather", "weather_note", true);
    }

    fn saves_group(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("grp_saves"), true);
        let bw = self.buttons_w(ui, &["b_open", "b_import", "csave_file", "csave_folder", "browse", "b_default"]);
        let mut act = "";
        self.toggle_card(ui, "save_backup", "save_backup", "save_backup_note", true);
        self.data_folder_card(ui, bw);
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
        match act {
            "saves" => match self.root.layer.clone() {
                Some(l) => {
                    let d = l.home.join("data");
                    let _ = std::fs::create_dir_all(&d);
                    paths::open(&d.display().to_string());
                }
                None => self.say(self.t("m_no_layer"), Kind::Warning),
            },
            "import" if self.root.layer.is_none() => self.say(self.t("m_no_layer"), Kind::Warning),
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
            _ => {}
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
            let (edit, clicked) = field_with_buttons(ui, &mut dir, &[self.t("browse"), self.t("b_default")], bw);
            browse = clicked == Some(0);
            default = clicked == Some(1);
            if edit.lost_focus() && !dir.trim().is_empty() {
                typed = Some(PathBuf::from(dir.trim().trim_end_matches('\\')));
            }
        });
        seek(ui, self.t("data_folder"), folder_row.response.rect, false);
        ui.add_space(4.0);
        if let Some(t) = typed
            && t != layer.data
        {
            self.data_folder_chosen(t);
        }
        if browse && !self.picking() {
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
        if !self.saves_free() {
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
