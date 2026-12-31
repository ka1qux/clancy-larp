//! The Servers page ([`crate::servers`]): AmericasM (here or not, where to get it), and its public
//! servers, searched and joined from here. The list is read when the page is opened, never before.

use super::page_modstore::{Row, store_row};
use super::*;
use crate::servers::{self, Failure, Server};

/// How long an answer serves the page opened again.
const FRESH: std::time::Duration = std::time::Duration::from_secs(60);
/// How often AmericasM is looked for on this PC while the page is shown (it may be installed meanwhile).
const LOOK: std::time::Duration = std::time::Duration::from_secs(3);
/// How many servers the list shows before "Show more".
const PAGE: usize = 20;

/// The page's state: the last list read and why a newer one is not there, the words searched for,
/// how many are shown, and whether AmericasM is here.
#[derive(Default)]
pub(super) struct ServersView {
    rx: Option<Receiver<Result<Vec<Server>, Failure>>>,
    list: Option<Vec<Server>>,
    failed: Option<Failure>,
    /// When the list was last asked for.
    asked: Option<std::time::Instant>,
    search: String,
    shown: usize,
    /// The page was drawn since it was opened ([`ServersView::left`]).
    open: bool,
    /// AmericasM on this PC, and when that was looked at.
    here: (Option<std::time::Instant>, bool),
}

impl ServersView {
    /// Another page is open: the next visit reads the list again, if it is no longer fresh.
    pub(super) fn left(&mut self) {
        self.open = false;
    }

    /// Whether a visit asks for the list again.
    fn due(&self) -> bool {
        self.rx.is_none() && self.asked.is_none_or(|at| at.elapsed() >= FRESH)
    }

    fn answered(&mut self, answer: Result<Vec<Server>, Failure>) {
        self.rx = None;
        // The last list stays in sight where a newer one could not be read.
        match answer {
            Ok(list) => {
                self.list = Some(list);
                self.failed = None;
            }
            Err(why) => self.failed = Some(why),
        }
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        match rx.try_recv() {
            Ok(answer) => self.answered(answer),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.answered(Err(Failure::Answer)),
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// The list asked for on a thread of its own.
    fn ask(&mut self) {
        self.asked = Some(std::time::Instant::now());
        // The tests draw the page with no network.
        if cfg!(test) {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(servers::fetch());
        });
        self.rx = Some(rx);
    }

    fn installed(&mut self) -> bool {
        if !cfg!(test) && self.here.0.is_none_or(|at| at.elapsed() >= LOOK) {
            self.here = (Some(std::time::Instant::now()), servers::installed());
        }
        self.here.1
    }
}

/// The servers whose name, description and tags have every word of `query` (whatever its case and accents).
fn found<'a>(list: &'a [Server], query: &str) -> Vec<&'a Server> {
    let query = search::norm(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    list.iter()
        .filter(|s| {
            let text = search::norm(&format!("{} {} {}", s.name, s.about, s.tags.join(" ")));
            words.iter().all(|w| text.contains(w))
        })
        .collect()
}

impl App {
    pub(super) fn page_servers(&mut self, ui: &mut egui::Ui) {
        self.servers.poll();
        if !self.servers.open {
            self.servers.open = true;
            if self.servers.due() {
                self.servers.ask();
            }
        }
        let here = self.servers.installed();
        head(ui, self.t("grp_americasm"), true);
        card(ui, self.t("srv_app"), self.t("srv_app_note"), true, |ui| {
            if here {
                ui.label(RichText::new(self.t("srv_app_here")).font(strong()).color(c::GOOD));
            } else if button(ui, self.t("srv_app_get"), true, 0.0, CTL_H).on_hover_text(self.t("srv_app_get_tip")).clicked() {
                paths::open(servers::DOWNLOAD_URL);
            }
        });
        // Clancy's own way to play together, which is in the game and not here.
        self.foot(ui, "srv_own");
        head(ui, self.t("grp_servers"), false);
        self.servers_list(ui, here);
    }

    /// The search, how many, and the servers, those with more players first.
    fn servers_list(&mut self, ui: &mut egui::Ui, here: bool) {
        let asking = self.servers.rx.is_some();
        let mut again = false;
        ui.horizontal_wrapped(|ui| {
            let hint = self.t("srv_search");
            ui.add_sized(vec2(ui.available_width().clamp(160.0, 300.0), CTL_H), egui::TextEdit::singleline(&mut self.servers.search).hint_text(hint).font(body()).margin(vec2(10.0, 6.0)));
            again = ui.add_enabled_ui(!asking, |ui| button(ui, self.t("b_refresh"), false, 0.0, CTL_H)).inner.clicked();
        });
        ui.add_space(SP_XS);
        if let Some(why) = self.servers.failed {
            let said = self.t(if why == Failure::Offline { "srv_offline" } else { "srv_answer" });
            let said = if self.servers.list.is_some() { format!("{said} {}", self.t("srv_kept")) } else { said.to_owned() };
            again |= banner_action(ui, &said, true, (!asking).then(|| self.t("b_retry")));
            ui.add_space(SP_XS);
        }
        if again {
            self.servers.ask();
        }
        if asking {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        let Some(list) = self.servers.list.clone() else {
            if asking {
                ui.label(RichText::new(self.t("srv_loading")).color(c::SUB));
            }
            return;
        };
        let found = found(&list, &self.servers.search);
        if found.is_empty() {
            ui.label(RichText::new(self.t(if list.is_empty() { "srv_none" } else { "srv_no_match" })).color(c::SUB));
            return;
        }
        let players: u32 = found.iter().map(|s| s.players).sum();
        ui.label(RichText::new(fmt(self.t("srv_count"), &[&found.len().to_string(), &players.to_string()])).font(desc()).color(c::SUB));
        ui.add_space(SP_XS);
        self.servers.shown = self.servers.shown.max(PAGE);
        let mut join = None;
        for s in found.iter().take(self.servers.shown) {
            // Why it cannot be joined now, in the button's tip.
            let off = if !here {
                Some("srv_need_app")
            } else if !self.running.1.is_empty() {
                Some("m_close_game")
            } else if s.full() {
                Some("srv_full")
            } else {
                None
            };
            let row = Row {
                title: &s.name,
                badge: s.whitelist.then(|| (self.t("srv_whitelist"), c::WARN)),
                meta: if s.places > 0 { fmt(self.t("srv_players"), &[&s.players.to_string(), &s.places.to_string()]) } else { String::new() },
                repo: None,
                desc: s.about.clone(),
                chips: s.tags.iter().map(|t| (t.clone(), c::SUB)).collect(),
                reason: None,
            };
            store_row(ui, &row, "", |ui| {
                let word = self.t("srv_join");
                let r = ui.add_enabled_ui(off.is_none(), |ui| button_said(ui, word, &format!("{word}: {}", s.name), false, 120.0, 30.0)).inner;
                let r = match off {
                    Some(why) => r.on_disabled_hover_text(self.t(why)),
                    None => r.on_hover_text(self.t("srv_join_tip")),
                };
                if r.clicked() {
                    join = Some(s.id.clone());
                }
            });
        }
        if found.len() > self.servers.shown && button(ui, &fmt(self.t("mcat_list_next"), &[&(found.len() - self.servers.shown).to_string()]), false, 0.0, 30.0).clicked() {
            self.servers.shown += PAGE;
        }
        if let Some(link) = join.and_then(|id| self.join_link(&id)) {
            paths::open(&link);
        }
    }

    /// The link that joins the server `id`, AmericasM and the game looked at again first; none
    /// (said where it is the game) when it cannot be joined.
    fn join_link(&mut self, id: &str) -> Option<String> {
        if !self.running.1.is_empty() || self.game_running_here() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return None;
        }
        self.servers.here.0 = None;
        if self.servers.installed() { servers::link(id) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::folder;
    use super::*;

    fn server(n: u32, name: &str, players: u32) -> Server {
        Server { id: format!("cta:{n:032x}"), name: name.into(), about: "Vida séria em Leonida".into(), tags: vec!["roleplay".into(), "PT".into()], players, places: 32, whitelist: false }
    }

    /// The page drawn: the words on it, and each button's name and whether it can be pressed.
    fn draw(app: &mut App, ctx: &egui::Context, size: egui::Vec2) -> (String, Vec<(String, bool)>) {
        let (mut words, mut buttons) = (String::new(), Vec::new());
        for _ in 0..2 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.draw_page(ui));
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            let of = |role: egui::Role| nodes.iter().filter(move |(_, n)| n.role() == role).map(|(_, n)| n);
            words = of(egui::Role::Label).filter_map(|n| n.value().or(n.label())).collect::<Vec<_>>().join("\n");
            buttons = of(egui::Role::Button).filter_map(|n| Some((n.label()?.to_owned(), !n.is_disabled()))).collect();
        }
        (words, buttons)
    }

    fn window(name: &str) -> (PathBuf, App, egui::Context) {
        let (dir, mut app) = folder(name);
        app.page = SERVERS;
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        style(&ctx);
        ctx.enable_accesskit();
        (dir, app, ctx)
    }

    #[test]
    fn a_search_reads_names_descriptions_and_tags_without_accents() {
        let list = [server(1, "Praia RP", 3), server(2, "Corrida", 0)];
        let names = |q: &str| found(&list, q).iter().map(|s| s.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names(""), ["Praia RP", "Corrida"]);
        assert_eq!(names("  pt SERIA "), ["Praia RP", "Corrida"]);
        assert_eq!(names("praia leonida"), ["Praia RP"]);
        assert!(names("praia corrida").is_empty());
    }

    /// The list is asked for when the page is opened, once while it is fresh, and never before.
    #[test]
    fn the_list_is_asked_for_only_when_the_page_opens() {
        let (dir, mut app, ctx) = window("servers-asked");
        app.page = HOME;
        let frame = |app: &mut App| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(716.0, 640.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.page_panel(ui));
            out.textures_delta.clear();
        };
        frame(&mut app);
        assert!(app.servers.asked.is_none());
        app.page = SERVERS;
        frame(&mut app);
        let first = app.servers.asked;
        assert!(first.is_some());
        app.page = HOME;
        frame(&mut app);
        assert!(!app.servers.open);
        app.page = SERVERS;
        frame(&mut app);
        assert_eq!(app.servers.asked, first, "still fresh");
        // A minute later: again at the next visit, not while the page stays open.
        app.servers.asked = std::time::Instant::now().checked_sub(FRESH);
        let old = app.servers.asked;
        frame(&mut app);
        assert_eq!(app.servers.asked, old);
        app.servers.left();
        frame(&mut app);
        assert_ne!(app.servers.asked, old);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failure_is_said_and_the_last_list_stays() {
        let (dir, mut app, ctx) = window("servers-failed");
        app.servers.answered(Err(Failure::Offline));
        let (words, buttons) = draw(&mut app, &ctx, vec2(716.0, 2000.0));
        assert!(words.contains(app.t("srv_offline")) && !words.contains(app.t("srv_kept")), "{words}");
        assert!(buttons.iter().any(|(b, on)| b == app.t("b_retry") && *on));
        app.servers.answered(Ok(vec![server(1, "Praia RP", 3)]));
        let (words, _) = draw(&mut app, &ctx, vec2(716.0, 2000.0));
        assert!(words.contains("Praia RP") && !words.contains(app.t("srv_offline")), "{words}");
        app.servers.answered(Err(Failure::Answer));
        let (words, _) = draw(&mut app, &ctx, vec2(716.0, 2000.0));
        assert!(words.contains("Praia RP") && words.contains(app.t("srv_answer")) && words.contains(app.t("srv_kept")), "{words}");
        // Nothing found, and no server at all, are two different words.
        app.servers.search = "nowhere".into();
        assert!(draw(&mut app, &ctx, vec2(716.0, 2000.0)).0.contains(app.t("srv_no_match")));
        app.servers.answered(Ok(Vec::new()));
        assert!(draw(&mut app, &ctx, vec2(716.0, 2000.0)).0.contains(app.t("srv_none")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Join can be pressed only with AmericasM here, the game closed and a place left; no link is
    /// opened otherwise.
    #[test]
    fn a_server_is_joined_only_where_it_can_be() {
        let (dir, mut app, ctx) = window("servers-join");
        app.servers.answered(Ok(vec![server(1, "Full", 32), server(2, "Open", 3)]));
        let can = |app: &mut App| {
            let (_, buttons) = draw(app, &ctx, vec2(716.0, 2000.0));
            let of = |name: &str| buttons.iter().find(|(b, _)| *b == format!("{}: {name}", app.t("srv_join"))).unwrap_or_else(|| panic!("{buttons:?}")).1;
            (of("Full"), of("Open"), buttons.iter().any(|(b, _)| b == app.t("srv_app_get")))
        };
        assert_eq!(can(&mut app), (false, false, true));
        assert_eq!(app.join_link(&server(2, "", 0).id), None);
        app.servers.here.1 = true;
        assert_eq!(can(&mut app), (false, true, false));
        assert_eq!(app.join_link(&server(2, "", 0).id), Some(format!("americasm://connect/cta:{:032x}", 2)));
        assert_eq!(app.join_link("cta:2"), None);
        app.running = (Some(std::time::Instant::now()), vec![4242]);
        assert_eq!(can(&mut app), (false, false, false));
        assert_eq!(app.join_link(&server(2, "", 0).id), None);
        assert_eq!(app.dialogs.back().map(|d| d.text.as_str()), Some(app.t("m_close_game")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
