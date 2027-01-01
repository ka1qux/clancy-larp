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
    /// The trust filter (0 all, 1 tried in the game, 2 verified) and the category chosen.
    filter: usize,
    category: Option<String>,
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

    /// The catalogue's list, read where it was not: `None` meanwhile (said on the page).
    fn mcat_list(&mut self, ui: &mut egui::Ui) -> Option<Vec<modstore::Entry>> {
        self.load_mcat();
        self.poll_mcat();
        match &self.mcat.list {
            Some(Ok(list)) => Some(list.clone()),
            Some(Err(e)) => {
                let e = e.clone();
                if banner_action(ui, &fmt(self.t("mcat_failed_list"), &[&e]), true, Some(self.t("b_retry"))) {
                    self.mcat.list = None;
                }
                None
            }
            None => {
                ui.label(RichText::new(self.t("mcat_loading")).color(c::SUB));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                None
            }
        }
    }

    /// A mod's trust as its row's badge: tried in the game, verified (its files checked), or not.
    fn badge(&self, e: &modstore::Entry) -> (&'static str, Color32) {
        match (e.verified, modstore::TRIED.contains(&e.id.as_str())) {
            (true, true) => (self.t("mcat_badge_tried"), c::GOOD),
            (true, false) => (self.t("mcat_badge_verified"), c::TEXT),
            _ => (self.t("mcat_badge_unverified"), c::WARN),
        }
    }

    /// The release a mod installs (a listed one's fixed release, else the catalogue's last).
    fn release_of(e: &modstore::Entry) -> &str {
        modstore::curated_of(&e.id).filter(|c| c.repo.eq_ignore_ascii_case(&e.repo)).map_or(e.tag.as_str(), |c| c.tag.as_str())
    }

    /// The mods installed from the catalogue, on Mods' Installed: each with its signers, whether it
    /// may use the network, the keys it shares, and Update and Remove.
    pub(super) fn catalog_installed(&mut self, ui: &mut egui::Ui, layer: &paths::Layer) {
        let installed = self.mcat_installed(layer);
        if installed.is_empty() {
            return;
        }
        // The catalogue read here too: an update is offered without the Catalogue tab opened first.
        self.load_mcat();
        self.poll_mcat();
        ui.add_space(SP_LG);
        ui.label(RichText::new(self.t("mcat_installed_title")).strong().color(c::TEXT));
        ui.add_space(SP_XS);
        let list = self.mcat.list.as_ref().and_then(|l| l.as_ref().ok()).cloned().unwrap_or_default();
        let busy = self.task.is_some() || !self.running.1.is_empty();
        let due: Vec<(String, modstore::Entry)> = installed.iter().filter_map(|(r, _, _)| Some((r.tag.clone(), newer_of(r, &list)?.clone()))).collect();
        if due.len() > 1 {
            let clicked = ui.add_enabled_ui(!busy, |ui| button(ui, &fmt(self.t("b_update_all"), &[&due.len().to_string()]), true, 0.0, 30.0).clicked()).inner;
            ui.add_space(SP_SM);
            if clicked {
                self.ask_update_all(&due, &list, &installed);
            }
        } else if due.is_empty() && !list.is_empty() {
            ui.label(RichText::new(self.t("mcat_all_latest")).font(desc()).color(c::SUB));
            ui.add_space(SP_XS);
        }
        for (rec, signers, network) in &installed {
            let entry = list.iter().find(|e| e.id == rec.id);
            let name = entry.map_or(rec.id.as_str(), |e| e.name.as_str());
            let signed: Vec<String> = signers.iter().map(|(f, by)| if by.is_empty() { fmt(self.t("mcat_unsigned"), &[f]) } else { fmt(self.t("mcat_signed"), &[f, by]) }).collect();
            let mut chips = Vec::new();
            if *network {
                chips.push((self.t("mcat_chip_network").to_owned(), c::WARN));
            }
            for (key, other) in clashes(&rec.id, installed.iter().map(|(r, _, _)| r.id.as_str())) {
                let other = list.iter().find(|e| e.id == other).map_or(other, |e| e.name.as_str());
                chips.push((fmt(self.t("mcat_chip_clash"), &[key, other]), c::WARN));
            }
            let newer = newer_of(rec, &list);
            let meta = match newer {
                Some(e) => fmt(self.t("mcat_update_to"), &[&rec.tag, Self::release_of(e)]),
                None => rec.tag.clone(),
            };
            let row = Row { title: name, badge: entry.map(|e| self.badge(e)), meta, repo: Some(&rec.repo), desc: signed.join(" · "), chips, reason: None };
            let mut act = None;
            store_row(ui, &row, self.t("b_mod_page"), |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if newer.is_some() && button(ui, self.t("b_update_mod"), false, 120.0, 30.0).clicked() {
                        act = Some(true);
                    }
                    if button(ui, self.t("b_remove"), false, 120.0, 30.0).clicked() {
                        act = Some(false);
                    }
                });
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
    }

    /// The catalogue's sub-tab of Mods: what it is (third-party code), the search and the filters, how
    /// many, and the list: tried in the game first, then verified, then the others.
    pub(super) fn catalog_group(&mut self, ui: &mut egui::Ui, layer: &paths::Layer) {
        head(ui, self.t("grp_mod_catalog"), true);
        banner(ui, self.t("mcat_trust"), true);
        let Some(list) = self.mcat_list(ui) else { return };
        let installed = self.mcat_installed(layer);
        // The search, the trust filter and the count on a line; the categories under them.
        let filters = [self.t("mcat_filter_all"), self.t("mcat_filter_tried"), self.t("mcat_filter_verified")];
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            let hint = self.t("mcat_search");
            ui.add_sized(vec2(ui.available_width().clamp(160.0, 300.0), CTL_H), egui::TextEdit::singleline(&mut self.mcat.search).hint_text(hint).font(body()).margin(vec2(10.0, 6.0)));
            ui.add_space(SP_SM);
            pick = segments(ui, "mcat_trust_filter", &filters, Some(self.mcat.filter), f32::INFINITY);
        });
        if let Some(n) = pick {
            self.mcat.filter = n;
            self.mcat.shown = PAGE;
        }
        let mut categories: Vec<&str> = list.iter().map(|e| e.category.as_str()).filter(|c| !c.is_empty()).collect();
        categories.sort_unstable();
        categories.dedup();
        let mut labels = vec![self.t("mcat_all_categories")];
        labels.extend(categories.iter().copied());
        let sel = self.mcat.category.as_deref().and_then(|c| categories.iter().position(|x| *x == c)).map_or(0, |i| i + 1);
        ui.add_space(SP_XS);
        if let Some(n) = segments(ui, "mcat_categories", &labels, Some(sel), ui.available_width()) {
            self.mcat.category = (n > 0).then(|| categories[n - 1].to_owned());
            self.mcat.shown = PAGE;
        }
        let words = self.mcat.search.to_lowercase();
        let mut found: Vec<&modstore::Entry> = list
            .iter()
            .filter(|e| !installed.iter().any(|(r, _, _)| r.id == e.id))
            .filter(|e| match self.mcat.filter {
                1 => e.verified && modstore::TRIED.contains(&e.id.as_str()),
                2 => e.verified,
                _ => true,
            })
            .filter(|e| self.mcat.category.as_ref().is_none_or(|c| &e.category == c))
            .filter(|e| words.is_empty() || format!("{} {} {}", e.name, e.description, e.category).to_lowercase().contains(&words))
            .collect();
        // Tried in the game, then verified, then the others; the ones that cannot be installed last.
        let rank = |e: &modstore::Entry| (e.incompatible || e.redundant, !(e.verified && modstore::TRIED.contains(&e.id.as_str())), !e.verified);
        found.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        if self.mcat.shown == 0 {
            self.mcat.shown = PAGE;
        }
        ui.add_space(SP_XS);
        ui.label(RichText::new(fmt(self.t("mcat_count"), &[&found.len().min(self.mcat.shown).to_string(), &found.len().to_string()])).font(desc()).color(c::SUB));
        ui.add_space(SP_XS);
        let busy = self.task.is_some();
        let game_open = !self.running.1.is_empty();
        let vise = self.has_cap(caps::VISE);
        let mut ask: Option<modstore::Entry> = None;
        for e in found.iter().take(self.mcat.shown) {
            let mut meta = Vec::new();
            if !e.category.is_empty() && e.category != "other" {
                meta.push(e.category.clone());
            }
            let release = Self::release_of(e);
            if !release.is_empty() {
                meta.push(release.to_owned());
            }
            if !e.licence.is_empty() {
                meta.push(e.licence.clone());
            }
            if e.works.1 > 0 {
                meta.push(fmt(self.t("mcat_works"), &[&e.works.0.to_string(), &e.works.1.to_string()]));
            }
            let mut chips = Vec::new();
            if e.network_said {
                chips.push((self.t("mcat_chip_network").to_owned(), c::WARN));
            }
            for id in modstore::needs(e, &list) {
                let name = list.iter().find(|x| x.id == id).map_or(id.clone(), |x| x.name.clone());
                chips.push((fmt(self.t("mcat_chip_needs"), &[&name]), c::SUB));
            }
            let ids = installed.iter().map(|(r, _, _)| r.id.as_str());
            for (key, other) in clashes(&e.id, ids) {
                let other = list.iter().find(|x| x.id == other).map_or(other, |x| x.name.as_str());
                chips.push((fmt(self.t("mcat_chip_clash"), &[key, other]), c::WARN));
            }
            // Why it is not offered, or what it is said to do, under its words.
            let reason = if e.incompatible {
                Some(self.t(if vise { "mcat_incompatible_unlisted" } else { "mcat_incompatible" }))
            } else if e.redundant {
                Some(self.t("mcat_redundant"))
            } else {
                modstore::NOTES.iter().find(|(id, _)| *id == e.id).map(|(_, key)| self.t(key))
            };
            // The script engine's cost, on its own and on those that need it.
            let scripts = modstore::runs_scripts(&e.id) || modstore::needs(e, &list).iter().any(|id| modstore::runs_scripts(id));
            let reason = match (reason, scripts) {
                (Some(r), true) => Some(format!("{r}\n{}", self.t("mod_script_cost"))),
                (None, true) => Some(self.t("mod_script_cost").to_owned()),
                (r, false) => r.map(str::to_owned),
            };
            let row = Row { title: &e.name, badge: Some(self.badge(e)), meta: meta.join(" · "), repo: Some(&e.repo), desc: e.description.clone(), chips, reason: reason.as_deref() };
            store_row(ui, &row, self.t("b_mod_page"), |ui| {
                if e.redundant {
                    ui.add(egui::Label::new(RichText::new(self.t("mcat_redundant_short")).color(c::SUB)).wrap());
                } else if e.incompatible {
                    ui.add(egui::Label::new(RichText::new(self.t(if vise { "mcat_unlisted_short" } else { "mcat_incompatible_short" })).color(c::SUB)).wrap());
                } else {
                    // Off with the game open (its files in use), saying so.
                    let r = ui.add_enabled_ui(!busy && !game_open, |ui| button(ui, self.t("b_install"), false, 120.0, 30.0));
                    let r = if game_open { r.inner.on_disabled_hover_text(self.t("mcat_close_game")) } else { r.inner };
                    if r.clicked() {
                        ask = Some((*e).clone());
                    }
                }
            });
        }
        if found.len() > self.mcat.shown && button(ui, &fmt(self.t("mcat_list_next"), &[&(found.len() - self.mcat.shown).to_string()]), false, 0.0, 30.0).clicked() {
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
        let release = Self::release_of(e);
        let tried = e.verified && modstore::TRIED.contains(&e.id.as_str());
        let mut text = match (e.verified, tried) {
            (true, true) => fmt(self.t("mcat_ask_tried"), &[&e.name, release]),
            (true, false) => fmt(self.t("mcat_ask_verified"), &[&e.name, release]),
            _ => fmt(self.t("mcat_ask_unverified"), &[&e.name, &e.repo]),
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
        // A mod whose keys are not known: Clancy's own said.
        if modstore::curated_of(&e.id).is_none() {
            text = format!("{text}\n\n{}", self.t("mcat_keys_note"));
        }
        if !needed.is_empty() {
            let names: Vec<&str> = needed.iter().map(|n| n.name.as_str()).collect();
            text = format!("{text}\n\n{}", fmt(self.t("mcat_ask_needs"), &[&names.join(", ")]));
        }
        let unverified = !e.verified || needed.iter().any(|n| !n.verified);
        let mut all = needed;
        all.push(e.clone());
        if unverified {
            // Not verified: what it means in its detail, No first, and its Yes in words of its own.
            let labels = (self.t("b_install_anyway"), self.t("b_cancel"));
            self.ask_careful(text, self.t("mcat_ask_unverified_detail"), Kind::Warning, Then::ModInstall(all));
            if let Some(d) = self.dialogs.back_mut() {
                d.labels = Some(labels);
            }
        } else {
            let labels = (self.t("b_install"), self.t("b_cancel"));
            self.ask(text, Kind::Question, Then::ModInstall(all));
            if let Some(d) = self.dialogs.back_mut() {
                d.labels = Some(labels);
            }
        }
    }

    /// Update of every mod with a newer release asked once: each with its versions, and the mods the new ones need.
    fn ask_update_all(&mut self, due: &[(String, modstore::Entry)], list: &[modstore::Entry], installed: &[Looked]) {
        let all = with_what_they_need(due.iter().map(|(_, e)| e), list, |id| installed.iter().any(|(r, _, _)| r.id == id));
        let lines: Vec<String> = all
            .iter()
            .map(|e| match due.iter().find(|(_, d)| d.id == e.id) {
                Some((was, _)) => format!("{}: {}", e.name, fmt(self.t("mcat_update_to"), &[was, Self::release_of(e)])),
                None => format!("{}: {}", e.name, Self::release_of(e)),
            })
            .collect();
        let text = fmt(self.t("mcat_ask_update_all"), &[&lines.join("\n")]);
        let labels = (self.t("b_update_mod"), self.t("b_cancel"));
        if all.iter().all(|e| e.verified) {
            self.ask(text, Kind::Question, Then::ModInstall(all));
        } else {
            let text = format!("{text}\n\n{}", self.t("mcat_ask_update_unverified"));
            self.ask_careful(text, self.t("mcat_ask_unverified_detail"), Kind::Warning, Then::ModInstall(all));
        }
        if let Some(d) = self.dialogs.back_mut() {
            d.labels = Some(labels);
        }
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
            (Work::ModRemove(_), Ok(files)) => {
                let backups = self.root.layer.as_ref().map(|l| l.home.join("backups").join("mods").display().to_string()).unwrap_or_default();
                self.say(fmt(self.t("mcat_removed"), &[&files.len().to_string(), &backups]), Kind::Info);
            }
            (_, Err(e)) => self.say(fmt(self.t("mcat_failed"), &[&e]), Kind::Warning),
            _ => {}
        }
    }
}

/// The release `rec`'s mod has now, where it is another than the one installed.
fn newer_of<'a>(rec: &modstore::Record, list: &'a [modstore::Entry]) -> Option<&'a modstore::Entry> {
    list.iter().find(|e| e.id == rec.id).filter(|e| {
        let now = App::release_of(e);
        !now.is_empty() && now != rec.tag && (!e.verified || modstore::curated_of(&e.id).is_some())
    })
}

/// `which`, each once and after the mods it needs that are not `here`.
fn with_what_they_need<'a>(which: impl Iterator<Item = &'a modstore::Entry>, list: &[modstore::Entry], here: impl Fn(&str) -> bool) -> Vec<modstore::Entry> {
    let mut all: Vec<modstore::Entry> = Vec::new();
    for e in which {
        let needed = modstore::needs(e, list).into_iter().filter(|id| !here(id)).filter_map(|id| list.iter().find(|x| x.id == id));
        for one in needed.chain(std::iter::once(e)) {
            if !all.iter().any(|x| x.id == one.id) {
                all.push(one.clone());
            }
        }
    }
    all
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

/// A row of the catalogue, or of the Servers page's list (not one of the pages' rows the search finds: the
/// list is the network's).
pub(super) struct Row<'a> {
    pub(super) title: &'a str,
    /// Its trust: words and colour.
    pub(super) badge: Option<(&'static str, Color32)>,
    /// Its kind, release, licence and reports, on one line.
    pub(super) meta: String,
    /// Its repository, for its page's link.
    pub(super) repo: Option<&'a str>,
    /// Its description (two lines at most, the whole of it in the tip).
    pub(super) desc: String,
    /// What to know before installing it: words and colour.
    pub(super) chips: Vec<(String, Color32)>,
    /// Why it is not offered, or what it is said to do.
    pub(super) reason: Option<&'a str>,
}

/// The most characters of a description shown in a row (its end at a word).
const DESC_MOST: usize = 150;

/// `text` cut at a word within `most` characters, with an ellipsis where it was cut.
fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let head: String = text.chars().take(most).collect();
    let at = head.rfind(char::is_whitespace).filter(|&i| i > most / 2).unwrap_or(head.len());
    format!("{}…", head[..at].trim_end_matches([',', ';', ':', '.', ' ']))
}

/// A small label on a tint of its colour (a mod's trust, or what to know of it): a pill, filled and
/// with no edge, so that it does not read as a button.
fn chip(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| ui.label(RichText::new(text).font(small()).color(color)));
}

/// A row: its name and trust, its line of facts with its page's link, its description, what to know
/// of it and why it is not offered, on the left; its action on the right, at the middle's height.
pub(super) fn store_row(ui: &mut egui::Ui, row: &Row, page_words: &str, control: impl FnOnce(&mut egui::Ui)) {
    // The card's own colour, a line around it: a button of the fields' colour stands out on it.
    egui::Frame::new()
        .fill(c::CARD)
        .stroke(Stroke::new(1.0, c::CARD_LINE))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(egui::Margin::same(SP_MD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The words on the left, the action in a column of its own width on the right: nothing it
            // holds goes over the words nor past the row.
            const CONTROL: f32 = 130.0;
            ui.horizontal(|ui| {
                let words = (ui.available_width() - CONTROL - SP_MD).max(160.0);
                ui.vertical(|ui| {
                    ui.set_width(words);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(row.title).font(title_font()).color(c::TEXT));
                        if let Some((text, color)) = row.badge {
                            chip(ui, text, color);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        if !row.meta.is_empty() {
                            ui.label(RichText::new(&row.meta).font(desc()).color(c::SUB));
                        }
                        if let Some(repo) = row.repo
                            && ui.link(RichText::new(format!("{page_words} ↗")).font(desc()).color(c::SUB)).clicked()
                        {
                            open_repo(repo);
                        }
                    });
                    if !row.desc.is_empty() {
                        let short = cut(&row.desc, DESC_MOST);
                        let r = ui.add(egui::Label::new(RichText::new(&short).color(c::TEXT.gamma_multiply(0.85))).wrap());
                        if short != row.desc {
                            r.on_hover_text(&row.desc);
                        }
                    }
                    if !row.chips.is_empty() {
                        ui.add_space(SP_XS);
                        ui.horizontal_wrapped(|ui| {
                            for (text, color) in &row.chips {
                                chip(ui, text, *color);
                            }
                        });
                    }
                    if let Some(reason) = row.reason {
                        ui.add(egui::Label::new(RichText::new(reason).font(desc()).color(c::SUB)).wrap());
                    }
                });
                ui.allocate_ui_with_layout(vec2(CONTROL, ui.min_rect().height()), Layout::top_down(Align::Max).with_main_align(Align::Center), |ui| {
                    ui.set_max_width(CONTROL);
                    control(ui);
                });
            });
        });
    ui.add_space(SP_SM);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, repo: &str, tag: &str, verified: bool) -> modstore::Entry {
        modstore::Entry {
            id: id.into(),
            name: id.into(),
            repo: repo.into(),
            category: String::new(),
            description: String::new(),
            licence: String::new(),
            tag: tag.into(),
            works: (0, 0),
            network_said: false,
            verified,
            redundant: false,
            incompatible: false,
        }
    }

    #[test]
    fn a_mod_is_due_where_its_release_is_another() {
        let list = [entry("vise", "letilav0/VISE", "v9", true), entry("other", "x/other", "v2", false), entry("unknown", "x/unknown", "", false)];
        let rec = |id: &str, tag: &str| modstore::Record { id: id.into(), tag: tag.into(), ..Default::default() };
        let due = |id, tag| newer_of(&rec(id, tag), &list).map(|e| e.id.as_str());
        // A mod looked at goes to the release looked at, whatever the catalogue says.
        let ours = modstore::curated_of("vise").unwrap().tag.as_str();
        assert_eq!((due("vise", "v0.9.7"), due("vise", ours)), (Some("vise"), None));
        assert_eq!((due("other", "v1"), due("other", "v2")), (Some("other"), None));
        assert_eq!((due("unknown", "v1"), due("gone", "v1")), (None, None));
    }

    #[test]
    fn mods_updated_together_bring_what_they_need_once() {
        let list = [entry("no-honor", "noburuboer/gta6-no-honor", "", true), entry("extendedshops", "iMex6K/ExtendedShops", "", false), entry("vise", "letilav0/VISE", "", true)];
        let ids = |here: bool| with_what_they_need(list[..2].iter(), &list, |id| here && id == "vise").into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(ids(false), ["vise", "no-honor", "extendedshops"]);
        assert_eq!(ids(true), ["no-honor", "extendedshops"]);
    }
}
