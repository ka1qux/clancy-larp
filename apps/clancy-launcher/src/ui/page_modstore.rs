//! The Mods page's catalogue ([`crate::modstore`]): the community's mods, each installed by one
//! click from its GitHub release (verified ones first), those installed from here with their
//! signers and whether they use the network, updated or removed.

use super::*;
use crate::modstore;

/// The catalogue's state: read on a thread of its own once the page is seen, the words searched
/// for, how many are shown, and what the mods installed from here were looked at.
#[derive(Default)]
pub(super) struct ModStoreView {
    rx: Option<Receiver<Result<Vec<modstore::Entry>, String>>>,
    /// Whether the list was read for a clancy.exe that starts VISE (read again when that changes).
    vise: bool,
    list: Option<Result<Vec<modstore::Entry>, String>>,
    search: String,
    shown: usize,
    /// Each mod installed from here: its record, its files' signers, and whether one names a network
    /// library (read again after an install or a removal).
    installed: Option<Vec<Looked>>,
    /// Their signers and network libraries being read (each library read whole, Windows asked of
    /// its signature: not on the window's thread).
    looking: Option<Receiver<Vec<Looked>>>,
}

/// A mod installed from here, looked at: its record, its files' signers, and whether one names a
/// network library.
type Looked = (modstore::Record, Vec<(String, String)>, bool);

/// How many mods the list shows before "Show more".
const PAGE: usize = 20;

impl App {
    /// The catalogue read where it was not: the tracker's flagged repositories, then the mods (where
    /// the tracker cannot be read, only the verified mods are offered).
    fn load_mcat(&mut self) {
        let vise = self.has_cap(caps::VISE);
        if self.mcat.list.is_some() && self.mcat.vise != vise && self.mcat.rx.is_none() {
            self.mcat.list = None;
        }
        if self.mcat.list.is_some() || self.mcat.rx.is_some() {
            return;
        }
        self.mcat.vise = vise;
        // The tests draw the page with no network.
        if cfg!(test) {
            self.mcat.list = Some(Ok(Vec::new()));
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let tracker = clancy_net::text(modstore::TRACKER_URL).ok();
            let answer = clancy_net::text(modstore::CATALOG_URL).map_err(|e| format!("{e:#}")).and_then(|mods| {
                let flagged = tracker.as_deref().map(modstore::flagged).unwrap_or_default();
                let list = modstore::catalog(&mods, &flagged, vise).ok_or_else(|| "the catalogue could not be read".to_owned())?;
                Ok(if tracker.is_some() { list } else { list.into_iter().filter(|e| e.verified).collect() })
            });
            let _ = tx.send(answer);
        });
        self.mcat.rx = Some(rx);
    }

    fn poll_mcat(&mut self) {
        if let Some(rx) = &self.mcat.rx {
            match rx.try_recv() {
                Ok(answer) => {
                    self.mcat.list = Some(answer);
                    self.mcat.rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.mcat.list = Some(Err("the catalogue's thread ended without an answer".to_owned()));
                    self.mcat.rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    /// The mods installed from here: their records at once, their signers and network libraries read
    /// on a thread of their own once (again after a change), shown when read.
    fn mcat_installed(&mut self, layer: &paths::Layer) -> Vec<Looked> {
        if let Some(rx) = &self.mcat.looking
            && let Ok(v) = rx.try_recv()
        {
            self.mcat.installed = Some(v);
            self.mcat.looking = None;
        }
        if let Some(v) = &self.mcat.installed {
            return v.clone();
        }
        let records = modstore::installed(&layer.home);
        if self.mcat.looking.is_none() {
            let (tx, rx) = channel();
            let (mods, list) = (mods::main_dir(layer), records.clone());
            std::thread::spawn(move || {
                let looked: Vec<Looked> = list
                    .into_iter()
                    .map(|r| {
                        let (signers, network) = modstore::looked_at(&mods, &r);
                        (r, signers, network)
                    })
                    .collect();
                let _ = tx.send(looked);
            });
            self.mcat.looking = Some(rx);
        }
        records.into_iter().map(|r| (r, Vec::new(), false)).collect()
    }

    /// The catalogue's group of the Mods page.
    pub(super) fn catalog_group(&mut self, ui: &mut egui::Ui, layer: &paths::Layer) {
        self.load_mcat();
        self.poll_mcat();
        head(ui, self.t("grp_mod_catalog"), false);
        self.foot(ui, "mcat_intro");
        self.foot(ui, "mcat_keys_note");
        let installed = self.mcat_installed(layer);
        let list = match &self.mcat.list {
            Some(Ok(list)) => list.clone(),
            Some(Err(e)) => {
                let e = e.clone();
                if banner_action(ui, &fmt(self.t("mcat_failed_list"), &[&e]), true, Some(self.t("b_retry"))) {
                    self.mcat.list = None;
                }
                return;
            }
            None => {
                ui.label(RichText::new(self.t("mcat_loading")).color(c::SUB));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                return;
            }
        };
        let busy = self.task.is_some();
        // Installed from here: what each is, and Update or Remove.
        for (rec, signers, network) in &installed {
            let entry = list.iter().find(|e| e.id == rec.id);
            let name = entry.map_or(rec.id.as_str(), |e| e.name.as_str());
            let signed: Vec<String> = signers.iter().map(|(f, by)| if by.is_empty() { fmt(self.t("mcat_unsigned"), &[f]) } else { fmt(self.t("mcat_signed"), &[f, by]) }).collect();
            let mut note = format!("{} · {}\n{}", rec.repo, rec.tag, signed.join(" · "));
            if *network {
                note = format!("{note}\n{}", self.t("mcat_network_found"));
            }
            for (key, other) in clashes(&rec.id, installed.iter().map(|(r, _, _)| r.id.as_str())) {
                let other = list.iter().find(|e| e.id == other).map_or(other, |e| e.name.as_str());
                note = format!("{note}\n{}", fmt(self.t("mcat_clash"), &[key, other]));
            }
            let newer = entry.filter(|e| !e.tag.is_empty() && e.tag != rec.tag && !e.verified).or(entry.filter(|e| e.verified && modstore::curated_of(&e.id).is_some_and(|c| c.tag != rec.tag)));
            let mut act = None;
            store_row(ui, name, &note, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if button(ui, self.t("b_remove"), false, 130.0, 30.0).clicked() {
                        act = Some(false);
                    }
                    if newer.is_some() && button(ui, self.t("b_update_mod"), false, 130.0, 30.0).clicked() {
                        act = Some(true);
                    }
                });
                if button(ui, self.t("b_mod_page"), false, 130.0, 30.0).clicked() {
                    open_repo(&rec.repo);
                }
            });
            match act {
                Some(true) => {
                    if let Some(e) = newer.cloned() {
                        self.ask_install(&e, &list, &installed);
                    }
                }
                Some(false) => self.ask_remove(&rec.id, &list, &installed),
                None => {}
            }
        }
        // The search, then the list: verified first.
        let hint = self.t("mcat_search");
        ui.add_sized(vec2(ui.available_width().min(420.0), 30.0), egui::TextEdit::singleline(&mut self.mcat.search).hint_text(hint).font(body()).margin(vec2(10.0, 6.0)));
        ui.add_space(6.0);
        let words = self.mcat.search.to_lowercase();
        let found: Vec<&modstore::Entry> = list
            .iter()
            .filter(|e| !installed.iter().any(|(r, _, _)| r.id == e.id))
            .filter(|e| words.is_empty() || format!("{} {} {}", e.name, e.description, e.category).to_lowercase().contains(&words))
            .collect();
        if self.mcat.shown == 0 {
            self.mcat.shown = PAGE;
        }
        let mut ask: Option<modstore::Entry> = None;
        for e in found.iter().take(self.mcat.shown) {
            let trust = match (e.verified, modstore::TRIED.contains(&e.id.as_str())) {
                (true, true) => "mcat_verified",
                (true, false) => "mcat_verified_untried",
                _ => "mcat_unverified",
            };
            let mut tags = vec![self.t(trust).to_owned(), e.category.clone()];
            if !e.licence.is_empty() {
                tags.push(e.licence.clone());
            }
            // A verified mod's release is the one fixed here, not the catalogue's last.
            let tag = modstore::curated_of(&e.id).filter(|c| c.repo.eq_ignore_ascii_case(&e.repo)).map_or(e.tag.as_str(), |c| c.tag.as_str());
            if !tag.is_empty() {
                tags.push(tag.to_owned());
            }
            if e.works.1 > 0 {
                tags.push(fmt(self.t("mcat_works"), &[&e.works.0.to_string(), &e.works.1.to_string()]));
            }
            if e.network_said {
                tags.push(self.t("mcat_network_said").to_owned());
            }
            let description: String = e.description.chars().take(180).collect();
            let mut note = format!("{}\n{description}", tags.join(" · "));
            // Why it is not offered, in the row's words (its control a short word): VISE not started
            // by this clancy.exe, or a mod on it whose files the launcher does not know.
            let vise = self.has_cap(caps::VISE);
            if e.incompatible {
                note = format!("{note}\n{}", self.t(if vise { "mcat_incompatible_unlisted" } else { "mcat_incompatible" }));
            } else if let Some((_, key)) = modstore::NOTES.iter().find(|(id, _)| *id == e.id) {
                note = format!("{note}\n{}", self.t(key));
            } else if e.redundant {
                note = format!("{note}\n{}", self.t("mcat_redundant"));
            }
            store_row(ui, &e.name, &note, |ui| {
                if e.redundant {
                    ui.add(egui::Label::new(RichText::new(self.t("mcat_redundant_short")).color(c::SUB)).wrap());
                } else if e.incompatible {
                    ui.add(egui::Label::new(RichText::new(self.t(if vise { "mcat_unlisted_short" } else { "mcat_incompatible_short" })).color(c::SUB)).wrap());
                } else if ui.add_enabled_ui(!busy, |ui| button(ui, self.t("b_install"), e.verified, 130.0, 30.0)).inner.clicked() {
                    ask = Some((*e).clone());
                }
                if button(ui, self.t("b_mod_page"), false, 130.0, 30.0).clicked() {
                    open_repo(&e.repo);
                }
            });
        }
        if found.len() > self.mcat.shown && button(ui, self.t("b_list_next"), false, 0.0, 30.0).clicked() {
            self.mcat.shown += PAGE;
        }
        if let Some(e) = ask {
            self.ask_install(&e, &list, &installed);
        }
    }

    /// Install asked: what it is said (third-party code, not looked at; a verified mod's tag), and
    /// the mods it needs, installed with it when the player says yes.
    fn ask_install(&mut self, e: &modstore::Entry, list: &[modstore::Entry], installed: &[Looked]) {
        let needed: Vec<modstore::Entry> = modstore::needs(e, list).into_iter().filter(|id| !installed.iter().any(|(r, _, _)| &r.id == id)).filter_map(|id| list.iter().find(|x| x.id == id).cloned()).collect();
        let mut text = if e.verified {
            let tag = modstore::curated_of(&e.id).map_or("", |c| c.tag.as_str());
            fmt(self.t("mcat_ask_verified"), &[&e.name, tag])
        } else {
            fmt(self.t("mcat_ask_unverified"), &[&e.name, &e.repo])
        };
        if e.network_said {
            text = format!("{text}\n\n{}", self.t("mcat_ask_network"));
        }
        if let Some((_, key)) = modstore::NOTES.iter().find(|(id, _)| *id == e.id) {
            text = format!("{text}\n\n{}", self.t(key));
        }
        let ids = installed.iter().map(|(r, _, _)| r.id.as_str()).chain(std::iter::once(e.id.as_str()));
        for (key, other) in clashes(&e.id, ids) {
            let other = list.iter().find(|x| x.id == other).map_or(other, |x| x.name.as_str());
            text = format!("{text}\n\n{}", fmt(self.t("mcat_clash"), &[key, other]));
        }
        if !needed.is_empty() {
            let names: Vec<&str> = needed.iter().map(|n| n.name.as_str()).collect();
            text = format!("{text}\n\n{}", fmt(self.t("mcat_ask_needs"), &[&names.join(", ")]));
        }
        let mut all = needed;
        all.push(e.clone());
        self.ask(text, Kind::Warning, Then::ModInstall(all));
    }

    /// Remove asked: a mod alone, or VISE with the mods installed on it (said first).
    fn ask_remove(&mut self, id: &str, list: &[modstore::Entry], installed: &[Looked]) {
        let on_it: Vec<String> = installed.iter().map(|(r, _, _)| r.id.clone()).filter(|i| i != id && modstore::curated_of(i).and_then(|c| c.needs.as_deref()) == Some(id)).collect();
        if on_it.is_empty() {
            self.mod_work(Work::ModRemove(vec![id.to_owned()]));
            return;
        }
        let names: Vec<&str> = on_it.iter().map(|i| list.iter().find(|e| &e.id == i).map_or(i.as_str(), |e| e.name.as_str())).collect();
        let mut ids = vec![id.to_owned()];
        ids.extend(on_it.iter().cloned());
        self.ask(fmt(self.t("mcat_ask_remove_with"), &[&names.join(", ")]), Kind::Warning, Then::ModRemove(ids));
    }

    /// An install or a removal started, never with this folder's game open (its files are in use).
    pub(super) fn mod_work(&mut self, work: Work) {
        if self.game_running_here() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        self.start_task(work);
    }

    /// An install or a removal ended: the lists read again, and what was done said.
    pub(super) fn mod_work_done(&mut self, work: &Work, result: Result<Vec<String>, String>) {
        self.mcat.installed = None;
        self.mcat.looking = None;
        self.mods_view = None;
        match (work, result) {
            (Work::ModInstall(entries), Ok(lines)) => {
                let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
                let (restored, keys): (Vec<&String>, Vec<&String>) = lines.iter().partition(|l| l.starts_with(modstore::RESTORED));
                let mut text = fmt(self.t("mcat_done"), &[&names.join(", ")]);
                if !keys.is_empty() {
                    let keys: Vec<&str> = keys.iter().map(|k| k.as_str()).collect();
                    text = format!("{text}\n\n{}", fmt(self.t("mcat_keys_written"), &[&keys.join(", ")]));
                }
                if !restored.is_empty() {
                    let files: Vec<&str> = restored.iter().map(|r| r.trim_start_matches(modstore::RESTORED)).collect();
                    text = format!("{text}\n\n{}", fmt(self.t("mcat_restored"), &[&files.join(", ")]));
                }
                self.say(text, Kind::Info);
            }
            (Work::ModRemove(_), Ok(files)) => self.say(fmt(self.t("mcat_removed"), &[&files.len().to_string()]), Kind::Info),
            (_, Err(e)) => self.say(fmt(self.t("mcat_failed"), &[&e]), Kind::Warning),
            _ => {}
        }
    }
}

/// The keys `id` takes that another installed mod takes too: `(key, that mod)`.
fn clashes<'a>(id: &str, installed: impl Iterator<Item = &'a str> + Clone) -> Vec<(&'static str, &'static str)> {
    modstore::CLASHES
        .iter()
        .filter_map(|(a, b, key)| {
            let other = if *a == id { b } else if *b == id { a } else { return None };
            installed.clone().any(|i| i == *other).then_some((*key, *other))
        })
        .collect()
}

/// A mod's page on GitHub opened (`owner/repo`, its name checked: no other address is opened).
fn open_repo(repo: &str) {
    let fine = repo.split('/').count() == 2 && !repo.contains("..") && repo.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c));
    if fine {
        paths::open(&format!("https://github.com/{repo}"));
    }
}

/// A row of the catalogue: its name and note on the left, its buttons on the right (not one of the
/// pages' rows the search finds: the list is the network's).
fn store_row(ui: &mut egui::Ui, title: &str, note: &str, control: impl FnOnce(&mut egui::Ui)) {
    // The card's own colour, a line around it: a button of the fields' colour stands out on it.
    egui::Frame::new()
        .fill(c::CARD)
        .stroke(Stroke::new(1.0, c::CARD_LINE))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(egui::Margin::same(SP_MD as i8))
        .show(ui, |ui| {
        ui.set_width(ui.available_width());
        // The words on the left, the control in a column of its own width on the right: nothing it
        // holds goes over the words nor past the row.
        const CONTROL: f32 = 150.0;
        ui.horizontal(|ui| {
            let words = (ui.available_width() - CONTROL - SP_MD).max(160.0);
            ui.vertical(|ui| {
                ui.set_width(words);
                ui.add(egui::Label::new(RichText::new(title).strong().color(c::TEXT)).wrap());
                ui.add(egui::Label::new(RichText::new(note).font(desc()).color(c::SUB)).wrap());
            });
            // Its buttons one under the other, on the right.
            ui.allocate_ui_with_layout(vec2(CONTROL, 0.0), Layout::top_down(Align::Max), |ui| {
                ui.set_max_width(CONTROL);
                control(ui);
            });
        });
    });
    ui.add_space(4.0);
}
