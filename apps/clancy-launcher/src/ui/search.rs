//! The search (Ctrl+K, Ctrl+F, or the button on the side bar): a box over the page that finds an
//! option of the launcher (or one of F10's) by what it is called or says, and goes to it: the page,
//! the group it is in, the row, lit for a moment ([`widgets::seek`]).
//!
//! The index is a table of the rows the pages draw, by their text keys (so that it reads in the
//! launcher's language and reaches pages not opened yet, with nothing drawn off screen), and F10's
//! options from the catalogue once it is loaded. A test draws every page and checks the table
//! against what they draw, so that a row added to a page and not here is caught.

use super::page_options::{CONTROLS_TAB, shown_in_f10};
use super::*;

pub(super) mod changed;

/// The most results shown.
const MAX_HITS: usize = 8;

/// The pages, as `PAGES` has them.
const HOME: usize = 0;
const GRAPHICS: usize = 1;
const CONTROLS: usize = 2;
const MODS: usize = 3;
const SUPPORT: usize = 4;

/// What a row needs of this PC or of the choices to be drawn on its page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    Always,
    /// More than one display (or a monitor chosen).
    Monitors,
    Nvidia,
    /// DLSS here (its DLL in the folder).
    Dlss,
    /// The AMD texture distance, offered on some cards.
    AmdTexture,
    /// The native keyboard and mouse controls, set up.
    Native,
    /// SDL3 for other controllers, on.
    Sdl,
    /// The PC read.
    Hw,
    /// A version installed before this one, to go back to.
    Prev,
}

/// A row of a page: where it is (the page and the heading above it, a text key, none before the
/// page's first) and its title and note (text keys, a note may be none), and the choice of
/// `launcher.ini` it sets (none for a row that is no choice of that file: a button, a folder, a
/// status). The list of the options changed from their default ([`changed`]) is made from these.
struct Row {
    page: usize,
    section: &'static str,
    title: &'static str,
    note: &'static str,
    need: Need,
    setting: &'static str,
}

const fn row(page: usize, section: &'static str, title: &'static str, note: &'static str) -> Row {
    Row { page, section, title, note, need: Need::Always, setting: "" }
}

const fn row_if(page: usize, section: &'static str, title: &'static str, note: &'static str, need: Need) -> Row {
    Row { page, section, title, note, need, setting: "" }
}

impl Row {
    /// The row sets this choice of `launcher.ini`.
    const fn sets(mut self, setting: &'static str) -> Row {
        self.setting = setting;
        self
    }
}

/// The text key of the title of the row that sets `setting` (the words its page gives it).
pub(super) fn title_of(setting: &str) -> Option<&'static str> {
    ROWS.iter().find(|r| !r.setting.is_empty() && r.setting == setting).map(|r| r.title)
}

/// The headings of the pages (text keys).
const SECTIONS: &[(usize, &str, Need)] = &[
    (HOME, "grp_status", Need::Always),
    (HOME, "grp_game", Need::Always),
    (GRAPHICS, "grp_window", Need::Always),
    (GRAPHICS, "grp_frame", Need::Always),
    (GRAPHICS, "grp_aa", Need::Always),
    (GRAPHICS, "grp_memory", Need::Always),
    (GRAPHICS, "grp_ultra", Need::Always),
    (CONTROLS, "grp_input", Need::Always),
    (CONTROLS, "grp_keys", Need::Native),
    (CONTROLS, "grp_mouse", Need::Always),
    (CONTROLS, "grp_pad", Need::Always),
    (MODS, "grp_fg_tools", Need::Always),
    (MODS, "grp_native_keys", Need::Always),
    (MODS, "grp_mods", Need::Always),
    (SUPPORT, "t_update", Need::Always),
    (SUPPORT, "grp_launcher_lang", Need::Always),
    (SUPPORT, "grp_files", Need::Always),
    (SUPPORT, "grp_cache", Need::Always),
    (SUPPORT, "grp_settings", Need::Always),
    (SUPPORT, "grp_launcher", Need::Always),
    (SUPPORT, "tab_advanced", Need::Always),
    (SUPPORT, "grp_debug", Need::Always),
    (SUPPORT, "grp_audio", Need::Always),
    (SUPPORT, "grp_weather", Need::Always),
    (SUPPORT, "grp_rt", Need::Always),
    (SUPPORT, "grp_pipelines", Need::Always),
    (SUPPORT, "grp_cpu", Need::Always),
    (SUPPORT, "grp_store", Need::Always),
    (SUPPORT, "grp_extra", Need::Always),
    (SUPPORT, "donors_top", Need::Always),
];

/// The rows of the pages, in the order they are drawn. The notes with `{0}` are searched without
/// it. Rows that come from F10's catalogue are added from it ([`App::items_with`]).
const ROWS: &[Row] = &[
    // Home: the status (a group, closed until opened), then the game.
    row(HOME, "grp_status", "st_layer", ""),
    row(HOME, "grp_status", "st_agility", ""),
    row(HOME, "grp_status", "st_fsr", ""),
    row_if(HOME, "grp_status", "st_dlss", "", Need::Nvidia),
    row(HOME, "grp_status", "st_xess", ""),
    row_if(HOME, "grp_status", "st_streamline", "", Need::Nvidia),
    row_if(HOME, "grp_status", "st_sdl", "", Need::Sdl),
    row_if(HOME, "grp_status", "st_rebar", "", Need::Hw),
    row_if(HOME, "grp_status", "st_driver", "", Need::Hw),
    row(HOME, "grp_status", "st_game", ""),
    row(HOME, "grp_status", "st_cache", ""),
    row(HOME, "grp_game", "game_folder", "browse_desc"),
    row(HOME, "grp_game", "reco", "reco_note"),
    row(HOME, "grp_game", "console", "console_note").sets("console"),
    row(HOME, "grp_game", "game_language", "game_language_note").sets("language"),
    row(HOME, "grp_game", "prompts", "prompts_note").sets("prompts"),
    row(HOME, "grp_game", "skip_intro", "skip_intro_note").sets("skip_intro"),
    // Graphics.
    row(GRAPHICS, "", "prof_title", "prof_note"),
    row(GRAPHICS, "grp_window", "window", "window_note").sets("window_mode"),
    row_if(GRAPHICS, "grp_window", "monitor", "monitor_note", Need::Monitors).sets("monitor"),
    row(GRAPHICS, "grp_window", "resolution", "resolution_note").sets("resolution"),
    row(GRAPHICS, "grp_window", "screen", "screen_note").sets("screen_size"),
    row(GRAPHICS, "grp_frame", "rate", "rate_note").sets("frame_rate"),
    row(GRAPHICS, "grp_frame", "vsync", "vsync_note").sets("vsync"),
    row(GRAPHICS, "grp_frame", "pacing", "pacing_note").sets("even_pacing"),
    row(GRAPHICS, "grp_frame", "hdr", "hdr_note").sets("hdr"),
    row(GRAPHICS, "grp_frame", "exposure", "exposure_note").sets("exposure"),
    row(GRAPHICS, "grp_aa", "upscaler", "upscaler_note").sets("upscaler"),
    row(GRAPHICS, "grp_aa", "fsr_version", "fsr_version_note").sets("fsr_version"),
    row_if(GRAPHICS, "grp_aa", "dlss_version", "dlss_version_note", Need::Dlss).sets("dlss_version"),
    row(GRAPHICS, "grp_aa", "sharpening", "sharpening_note").sets("sharpening"),
    row(GRAPHICS, "grp_aa", "framegen", "framegen_note").sets("frame_generation"),
    row_if(GRAPHICS, "grp_aa", "fg_backend", "fg_backend_note", Need::Nvidia).sets("fg_backend"),
    row(GRAPHICS, "grp_aa", "aniso", "aniso_note").sets("anisotropy"),
    row_if(GRAPHICS, "grp_aa", "tex_distance", "tex_distance_note", Need::AmdTexture).sets("amd_texture_distance"),
    row(GRAPHICS, "grp_memory", "texture", "texture_note").sets("texture_detail"),
    row(GRAPHICS, "grp_memory", "budget", "budget_note").sets("stream_budget"),
    row(GRAPHICS, "grp_memory", "upgrades", "upgrades_note").sets("texture_upgrades"),
    row(GRAPHICS, "grp_ultra", "ultra", "ultra_note").sets("quality_ultra"),
    // Controls (the keys of the native controls are added from the key map).
    row(CONTROLS, "grp_input", "input", "input_note").sets("input"),
    row(CONTROLS, "grp_input", "first_person", "first_person_note").sets("first_person"),
    row(CONTROLS, "grp_mouse", "sens", "").sets("mouse_sens"),
    row(CONTROLS, "grp_mouse", "invert", "invert_note").sets("invert_y"),
    row(CONTROLS, "grp_pad", "triggers", "triggers_note").sets("ds_triggers"),
    row(CONTROLS, "grp_pad", "sdl", "sdl_note").sets("sdl_pads"),
    // Mods.
    row(MODS, "grp_fg_tools", "os_title", "os_note"),
    row(MODS, "grp_fg_tools", "mfg_title", "mfg_note"),
    row(MODS, "grp_native_keys", "native_keys", "native_keys_note").sets("native_keys"),
    row(MODS, "grp_mods", "mods_load", "mods_load_note").sets("mods"),
    row(MODS, "grp_mods", "mods_folders", "mods_folders_note"),
    // Support, with the advanced options: the version and its updates first.
    row(SUPPORT, "t_update", "upd_installed", ""),
    row(SUPPORT, "t_update", "upd_versions", "upd_versions_note"),
    row_if(SUPPORT, "t_update", "upd_back", "upd_back_note", Need::Prev),
    row(SUPPORT, "t_update", "upd_tests", "upd_tests_note").sets("update_tests"),
    row(SUPPORT, "grp_launcher_lang", "lang_title", "lang_tip"),
    row(SUPPORT, "grp_files", "save_backup", "save_backup_note").sets("save_backup"),
    row(SUPPORT, "grp_files", "data_folder", "data_folder_note"),
    row(SUPPORT, "grp_files", "mem_check", "mem_check_note").sets("memory_check"),
    row(SUPPORT, "grp_files", "t_logs", "t_logs_note"),
    row(SUPPORT, "grp_files", "t_zip", "t_zip_note"),
    row(SUPPORT, "grp_files", "t_saves", "t_saves_note"),
    row(SUPPORT, "grp_cache", "t_cache", "t_cache_note"),
    row(SUPPORT, "grp_cache", "t_prepare", "t_prepare_note"),
    row(SUPPORT, "grp_cache", "cache_folder", "cache_folder_note"),
    row(SUPPORT, "grp_cache", "t_tdr", "t_tdr_note"),
    row(SUPPORT, "grp_settings", "t_share", "t_share_note"),
    row(SUPPORT, "grp_launcher", "close_on_play", "").sets("close_on_play"),
    row(SUPPORT, "grp_launcher", "t_reset", "t_reset_note"),
    row(SUPPORT, "grp_launcher", "t_reset_game", "t_reset_game_note"),
    row(SUPPORT, "grp_launcher", "t_page", "t_page_note"),
    row(SUPPORT, "grp_launcher", "t_donate", "t_donate_note"),
    row(SUPPORT, "grp_debug", "perf", "perf_note").sets("perf_panel"),
    row(SUPPORT, "grp_debug", "metrics", "metrics_note").sets("metrics"),
    row(SUPPORT, "grp_audio", "audio_lock", "audio_lock_note").sets("audio_lock"),
    row(SUPPORT, "grp_weather", "weather", "weather_note").sets("weather_fix"),
    row(SUPPORT, "grp_rt", "rt_omm", "rt_omm_note").sets("rt_omm"),
    row(SUPPORT, "grp_pipelines", "all_pipes", "all_pipes_note").sets("pipelines_all"),
    row(SUPPORT, "grp_pipelines", "wait", "wait_note").sets("pipeline_wait"),
    row(SUPPORT, "grp_cpu", "prio", "prio_note").sets("priority"),
    row(SUPPORT, "grp_cpu", "mmcss", "mmcss_note").sets("mmcss"),
    row(SUPPORT, "grp_store", "store_ultimate", "store_ultimate_note").sets("store_ultimate"),
    row(SUPPORT, "grp_store", "store_vice_city", "store_vice_city_note").sets("store_vice_city"),
    row(SUPPORT, "grp_store", "store_owned_title", "store_owned_note"),
    row(SUPPORT, "grp_extra", "extra_title", "extra"),
];

/// The options of F10's catalogue that Graphics shows as its own rows, with a title and a note of
/// the launcher's (as `distances` draws them): the option's key, its heading, its title and note.
const WIDE: [(&str, &str, &str, &str); 5] = [
    ("object_detail_distance", "grp_distance", "dist_render", "dist_render_note"),
    ("grass_lod", "grp_distance", "dist_grass", "dist_grass_note"),
    ("texture_distance_all", "grp_distance", "dist_textures", "dist_textures_note"),
    ("crowd_density", "grp_population", "dens_crowd", "dens_crowd_note"),
    ("traffic_density", "grp_population", "dens_traffic", "dens_traffic_note"),
];

/// What an entry of the index is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// A page: the search switches to it.
    Page,
    /// A heading of a page: it is scrolled to.
    Heading,
    /// A row: it is scrolled to and lit.
    Row,
}

/// The option an entry of the index stands for, where it is one that has a default to go back to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    None,
    /// A choice of `launcher.ini` (a row of [`ROWS`] that sets one).
    Setting(&'static str),
    /// An option of the game's own menu (F10), by the file that keeps it and its key.
    Game(options::Store, String),
}

/// What has to be opened to see an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    Nothing,
    /// Home's Status group.
    Status,
    /// This tab of F10's options (Graphics).
    Tab(usize),
}

/// An entry of the index: what it is called and where it is, and its words folded for the search.
#[derive(Clone, Debug)]
pub(super) struct Item {
    page: usize,
    title: String,
    /// "Page › Section", what is shown under the title.
    sub: String,
    /// The heading a row is under (its words, empty for none): where the search goes where the row
    /// itself is not drawn.
    section: String,
    kind: Target,
    open: Open,
    source: Source,
    /// The title, the place, the note and the rest of the note, folded ([`hay`]).
    t_n: String,
    s_n: String,
    n_n: String,
    m_n: String,
}

impl Item {
    fn new(page: usize, title: &str, sub: String, note: &str, more: &str) -> Item {
        Item {
            page,
            title: title.to_owned(),
            s_n: hay(&sub),
            sub,
            section: String::new(),
            kind: Target::Row,
            open: Open::Nothing,
            source: Source::None,
            t_n: hay(title),
            n_n: hay(note),
            m_n: hay(more),
        }
    }

    fn under(mut self, section: &str) -> Item {
        self.section = section.to_owned();
        self
    }

    fn of_kind(mut self, kind: Target) -> Item {
        self.kind = kind;
        self
    }

    fn opening(mut self, open: Open) -> Item {
        self.open = open;
        self
    }

    fn of(mut self, source: Source) -> Item {
        self.source = source;
        self
    }

    /// How well it answers `words` (folded): none if a word is nowhere in it. A word at the start of
    /// a word of the title weighs most, then one inside the title, in its place (page and heading),
    /// in its note, in the rest of its note; the whole title typed weighs more.
    fn score(&self, words: &[String], whole: &str) -> Option<u32> {
        let mut total = 0;
        for word in words {
            let w = word.as_str();
            let best = if self.t_n.match_indices(w).any(|(i, _)| i == 0 || !self.t_n[..i].ends_with(char::is_alphanumeric)) {
                10
            } else if self.t_n.contains(w) {
                6
            } else if self.s_n.contains(w) {
                3
            } else if self.n_n.contains(w) {
                2
            } else if self.m_n.contains(w) {
                1
            } else {
                return None;
            };
            total += best;
        }
        if self.t_n.split('\u{1}').any(|v| v == whole) {
            total += 20;
        }
        Some(total)
    }
}

/// `s` folded for the search: lower case, no accents (so that `resolucao` finds "Resolução"), and
/// no combining marks. Without a library: the Latin letters of the launcher's languages (Polish
/// and Turkish too) and the Cyrillic that has accents are mapped by hand; Chinese is left as it is.
pub(super) fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(char::to_lowercase) {
        match ch {
            // Combining marks (a text already taken apart, or the dot of a Turkish İ).
            '\u{300}'..='\u{36f}' => {}
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            other => out.push(fold(other)),
        }
    }
    out
}

/// A letter without its accent.
fn fold(ch: char) -> char {
    match ch {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ё' => 'е',
        'й' => 'и',
        other => other,
    }
}

/// `s` folded, and again without its hyphens after a separator (`v-sync` also reads `vsync`).
fn hay(s: &str) -> String {
    let n = norm(s);
    if n.contains('-') {
        let joined = n.replace('-', "");
        format!("{n}\u{1}{joined}")
    } else {
        n
    }
}

/// A text without its `{0}`... (a note filled in when it is drawn).
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut skip = false;
    for ch in text.chars() {
        match ch {
            '{' => skip = true,
            '}' if skip => skip = false,
            _ if !skip => out.push(ch),
            _ => {}
        }
    }
    out
}

/// The places in `items` of the best answers to `query`, at most `max`, the best first: every word
/// typed must be somewhere in an entry; ties keep the index's order.
pub(super) fn rank(items: &[Item], query: &str, max: usize) -> Vec<usize> {
    let folded = norm(query);
    let words: Vec<String> = folded.split_whitespace().map(str::to_owned).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let whole = words.join(" ");
    let mut hits: Vec<(u32, usize)> = items.iter().enumerate().filter_map(|(i, item)| item.score(&words, &whole).map(|s| (s, i))).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().take(max).map(|(_, i)| i).collect()
}

/// The search box's state.
#[derive(Default)]
pub(super) struct Search {
    pub(super) open: bool,
    pub(super) text: String,
    /// The result chosen (by the arrows, or under the pointer).
    pub(super) selected: usize,
    /// What had the keyboard's focus when the box opened, given back when it is shut.
    pub(super) back: Option<egui::Id>,
    pub(super) index: Vec<Item>,
    /// F10's options are in the index.
    pub(super) with_catalog: bool,
    /// Words to open the box with at the first frame (`--search`).
    pub(super) start: Option<String>,
    /// The field, to let go of its focus when the box is shut.
    pub(super) field: Option<egui::Id>,
}

/// The heading's own `Open` (Home's Status is a group that has to be opened).
fn open_of(section: &str) -> Open {
    if section == "grp_status" { Open::Status } else { Open::Nothing }
}

impl App {
    /// `text` typed in the box as soon as the window shows (`--search`, for a picture).
    pub fn search_on_start(&mut self, text: &str) {
        self.search.start = Some(text.to_owned());
    }

    /// Whether `need` is met on this PC, with these choices.
    fn needs(&self, need: Need) -> bool {
        match need {
            Need::Always => true,
            Need::Monitors => self.displays_now().len() > 1 || self.s.get("monitor") != "primary",
            Need::Nvidia => self.has_nvidia,
            Need::Dlss => play::has_dlss(self.root.layer.as_ref()),
            Need::AmdTexture => system::offers_amd_texture_distance(self.hw.as_ref()),
            Need::Native => play::native_keys_active(&self.s),
            Need::Sdl => self.s.on("sdl_pads"),
            Need::Hw => self.hw.is_some(),
            Need::Prev => self.prev_version().is_some(),
        }
    }

    /// F10's catalogue is loaded, in the launcher's language.
    fn catalog_ready(&self) -> bool {
        matches!(&self.opts.cat, Some((l, Some(_))) if *l == self.lang)
    }

    /// The index for this window: the pages, their headings and rows that are here ([`Need`]), and
    /// F10's options where the catalogue is.
    fn search_items(&self) -> Vec<Item> {
        self.items_with(&|need| self.needs(need))
    }

    /// The index, with `needs` saying which conditional rows are here.
    fn items_with(&self, needs: &dyn Fn(Need) -> bool) -> Vec<Item> {
        let page_name = |p: usize| self.t(PAGES[p].1);
        let path = |p: usize, section: &str| -> String {
            if section.is_empty() { page_name(p).to_owned() } else { format!("{} \u{203A} {}", page_name(p), section) }
        };
        let mut items: Vec<Item> = Vec::new();
        for (p, (id, name, _)) in PAGES.iter().enumerate() {
            let sub = crate::texts::find(self.lang, &format!("sub_{id}")).map_or("", |s| first_sentence(s).0);
            items.push(Item::new(p, self.t(name), sub.to_owned(), "", "").of_kind(Target::Page));
        }
        for &(page, key, need) in SECTIONS {
            if needs(need) {
                items.push(Item::new(page, self.t(key), page_name(page).to_owned(), "", "").of_kind(Target::Heading).opening(open_of(key)));
            }
        }
        for r in ROWS {
            if !needs(r.need) {
                continue;
            }
            let section = if r.section.is_empty() { "" } else { self.t(r.section) };
            let note = if r.note.is_empty() { String::new() } else { plain(self.t(r.note)) };
            let more = plain(self.more_of(r.note));
            let source = if r.setting.is_empty() { Source::None } else { Source::Setting(r.setting) };
            items.push(Item::new(r.page, self.t(r.title), path(r.page, section), &note, &more).under(section).opening(open_of(r.section)).of(source));
        }
        if needs(Need::Native) {
            let section = self.t("grp_keys");
            for f in &keymap::FUNCTIONS {
                items.push(Item::new(CONTROLS, self.t(&format!("kb_{}", f.id)), path(CONTROLS, section), "", "").under(section));
            }
        }
        // F10's options, by its tabs; those the launcher's own pages choose are left out, as on its pages.
        if let Some((lang, Some(cat))) = &self.opts.cat
            && *lang == self.lang
        {
            let managed = options::managed(&self.s);
            let mut any = [false; 2];
            for (n, tab) in cat.tabs.iter().enumerate() {
                let controls = tab.id == CONTROLS_TAB;
                let (page, head) = if controls { (CONTROLS, self.t("grp_game_controls")) } else { (GRAPHICS, self.t("grp_game_options")) };
                let sub = if controls { path(page, head) } else { format!("{} \u{203A} {}", path(page, head), tab.name) };
                for opt in tab.sections.iter().flat_map(|s| &s.opts).filter(|o| shown_in_f10(&managed, o)) {
                    any[usize::from(controls)] = true;
                    let (note, rest) = first_sentence(&opt.help);
                    items.push(
                        Item::new(page, &opt.name, sub.clone(), note, rest)
                            .under(head)
                            .opening(if controls { Open::Nothing } else { Open::Tab(n) })
                            .of(Source::Game(opt.store, opt.key.clone())),
                    );
                }
            }
            for (controls, on) in [(false, any[0]), (true, any[1])] {
                if on {
                    let (page, head) = if controls { (CONTROLS, self.t("grp_game_controls")) } else { (GRAPHICS, self.t("grp_game_options")) };
                    items.push(Item::new(page, head, page_name(page).to_owned(), "", "").of_kind(Target::Heading));
                }
            }
            // Graphics' distances and crowd, which are F10 options drawn as rows of their own.
            let all: Vec<&options::Opt> = cat.tabs.iter().flat_map(|t| &t.sections).flat_map(|s| &s.opts).collect();
            let mut heads: Vec<&str> = Vec::new();
            for (key, section, title, note) in WIDE {
                let Some(opt) = all.iter().find(|o| o.key == key) else { continue };
                let head = self.t(section);
                if !heads.contains(&section) {
                    heads.push(section);
                    items.push(Item::new(GRAPHICS, head, page_name(GRAPHICS).to_owned(), "", "").of_kind(Target::Heading));
                }
                items.push(Item::new(GRAPHICS, self.t(title), path(GRAPHICS, head), &plain(self.t(note)), &plain(self.more_of(note))).under(head).of(Source::Game(opt.store, opt.key.clone())));
            }
        }
        items
    }

    /// Opens the box, with the field in the keyboard's focus. Not over a question or a note, nor
    /// while the key editor waits for a key (the keys pressed then are its own).
    pub(super) fn open_search(&mut self, ctx: &egui::Context) {
        if self.search.open || self.changed.open || !self.dialogs.is_empty() || self.key_wait.is_some() {
            return;
        }
        // An open list would keep Esc for itself.
        egui::Popup::close_all(ctx);
        self.search.open = true;
        self.search.text.clear();
        self.search.selected = 0;
        self.search.back = ctx.memory(|m| m.focused());
        // F10's catalogue asked for now (it is read once a language), so that its options are found
        // before the page that shows them was ever opened.
        self.load_catalog();
        self.search.index = self.search_items();
        self.search.with_catalog = self.catalog_ready();
        ctx.request_repaint();
    }

    /// Shuts the box; `restore` gives the keyboard's focus back to what had it.
    pub(super) fn close_search(&mut self, ctx: &egui::Context, restore: bool) {
        self.search.open = false;
        self.search.text.clear();
        self.search.index = Vec::new();
        self.search.with_catalog = false;
        if let Some(field) = self.search.field.take() {
            ctx.memory_mut(|m| m.surrender_focus(field));
        }
        if let Some(id) = self.search.back.take()
            && restore
        {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        ctx.request_repaint();
    }

    /// Goes to an entry: its page, what has to be opened to see it, and (for a row or a heading)
    /// where the page scrolls to and lights ([`seek`]).
    fn go(&mut self, ctx: &egui::Context, item: &Item) {
        self.page = item.page;
        match item.open {
            Open::Nothing => {}
            Open::Status => self.status_open = true,
            Open::Tab(n) => self.opts.tab = n,
        }
        let goto = |heading: bool, fallback: Option<String>| Goto { title: item.title.clone(), heading, fallback, since: None, misses: 0, fades: false };
        match item.kind {
            Target::Page => clear_goto(ctx),
            Target::Heading => set_goto(ctx, goto(true, None)),
            Target::Row => set_goto(ctx, goto(false, (!item.section.is_empty()).then(|| item.section.clone()))),
        }
        ctx.request_repaint();
    }

    /// The box, over the page: the field, then the results (the arrows choose, Enter goes, a click
    /// goes, Esc or a click outside shuts it). Over it nothing else takes a key: Enter is the box's.
    pub(super) fn show_search(&mut self, ctx: &egui::Context) {
        if !self.search.open {
            return;
        }
        // A question or a note comes first.
        if !self.dialogs.is_empty() {
            self.close_search(ctx, false);
            return;
        }
        // F10's options join the index as soon as the catalogue is here.
        self.load_catalog();
        if !self.search.with_catalog {
            if self.catalog_ready() {
                self.search.index = self.search_items();
                self.search.with_catalog = true;
            } else if self.opts.rx.is_some() {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        // The keys of the list, taken before the field sees them (its own use of the arrows and of
        // Enter is not wanted here).
        let none = egui::Modifiers::NONE;
        let (down, up, enter) = ctx.input_mut(|i| (i.consume_key(none, egui::Key::ArrowDown), i.consume_key(none, egui::Key::ArrowUp), i.consume_key(none, egui::Key::Enter)));
        let moved = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let (hint, nothing) = (self.t("search_hint"), self.t("search_none"));
        let mut picked = None;
        let Search { text, selected, index, field: field_id, .. } = &mut self.search;
        let frame = egui::Frame::new()
            .fill(c::CARD)
            .stroke(Stroke::new(1.0, c::CARD_LINE))
            .corner_radius(CornerRadius::same(R_MD))
            .inner_margin(egui::Margin::same(SP_MD as i8))
            .shadow(shadow_dialog());
        let id = egui::Id::unique("search");
        // Near the top, as a command box is, not in the middle.
        let area = egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 72.0));
        let shown = egui::Modal::new(id).area(area).frame(frame).backdrop_color(c::BACKDROP).show(ctx, |ui| {
            let w = (ctx.content_rect().width() - 120.0).clamp(320.0, 600.0);
            ui.set_width(w);
            ui.spacing_mut().item_spacing = vec2(0.0, SP_XS);
            let before = text.clone();
            // The hint in SUB (egui's own is too faint on the field: 3.6:1).
            let field = ui
                .scope(|ui| {
                    ui.visuals_mut().weak_text_color = Some(c::SUB);
                    ui.add_sized(vec2(w, 40.0), egui::TextEdit::singleline(&mut *text).hint_text(hint).font(body()).align(Align2::LEFT_CENTER).margin(vec2(40.0, 8.0)))
                })
                .inner;
            paint_text(ui, pos2(field.rect.left() + 20.0, field.rect.center().y), Align2::CENTER_CENTER, "\u{E721}", icon(11.0), c::SUB);
            // Nothing else in the box takes the keyboard: the field keeps it.
            if !field.has_focus() {
                field.request_focus();
            }
            *field_id = Some(field.id);
            if *text != before {
                *selected = 0;
            }
            let hits = rank(&index[..], text.as_str(), MAX_HITS);
            let n = hits.len();
            if n > 0 {
                if down {
                    *selected = (*selected + 1) % n;
                }
                if up {
                    *selected = (*selected + n - 1) % n;
                }
                *selected = (*selected).min(n - 1);
            }
            if hits.is_empty() {
                if !text.trim().is_empty() {
                    ui.add_space(SP_SM);
                    ui.add_sized(vec2(w, 44.0), egui::Label::new(RichText::new(nothing).font(desc()).color(c::SUB)));
                }
                return;
            }
            ui.add_space(SP_SM);
            for (k, &i) in hits.iter().enumerate() {
                let item = &index[i];
                let (r, resp) = ui.allocate_exact_size(vec2(w, 52.0), Sense::CLICK);
                let label = format!("{}, {}", item.title, item.sub);
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, k == *selected, &label));
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                // The pointer chooses only by moving, so that it does not undo the arrows.
                if resp.hovered() && moved {
                    *selected = k;
                }
                if k == *selected {
                    let p = ui.painter();
                    p.rect_filled(r, CornerRadius::same(R_SM), c::NAV_SEL);
                    p.rect_filled(Rect::from_min_size(pos2(r.left(), r.top() + 10.0), vec2(3.0, r.height() - 20.0)), CornerRadius::same(1), c::ACCENT);
                }
                let room = r.width() - 28.0;
                clipped(ui, pos2(r.left() + 14.0, r.top() + 8.0), room, &item.title, title_font(), c::TEXT);
                clipped(ui, pos2(r.left() + 14.0, r.top() + 29.0), room, &item.sub, desc(), c::SUB);
                if resp.clicked() {
                    picked = Some(i);
                }
            }
            if enter && let Some(&i) = hits.get(*selected) {
                picked = Some(i);
            }
        });
        if let Some(i) = picked {
            let item = self.search.index[i].clone();
            self.go(ctx, &item);
            self.close_search(ctx, false);
        } else if shown.should_close() {
            self.close_search(ctx, true);
        }
    }
}

/// `text` on one line at `at`, cut with dots at `room` points.
fn clipped(ui: &egui::Ui, at: egui::Pos2, room: f32, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(at, galley, color);
}

#[cfg(test)]
mod tests {
    use super::super::tests::folder;
    use super::*;

    const NONE: egui::Modifiers = egui::Modifiers::NONE;

    fn size() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0))
    }

    /// A key pressed with `modifiers` held (said first, as the window says them).
    fn press(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        // Let go again in the frame, as a keyboard does: egui takes a press of a key still down for a repeat.
        vec![
            egui::Event::ModifiersChanged(modifiers),
            egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers },
            egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers },
        ]
    }

    /// A launcher folder of its own, the Graphics page open, F10's catalogue said to be missing
    /// (so that no `clancy.exe` is asked), and a window's context.
    fn window(name: &str) -> (PathBuf, App, egui::Context) {
        let (dir, mut app) = folder(name);
        app.opts.cat = Some((Lang::En, None));
        let ctx = egui::Context::default();
        fonts(&ctx, false);
        (dir, app, ctx)
    }

    /// A frame as the window runs it: the keys, then the box; whether Enter played.
    fn frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> bool {
        let input = egui::RawInput { screen_rect: Some(size()), events, ..Default::default() };
        let mut plays = false;
        let mut out = ctx.run_ui(input, |ui| {
            plays = app.keys(ui.ctx());
            app.show_search(ui.ctx());
        });
        out.textures_delta.clear();
        plays
    }

    /// A frame of `ctx` at `time` drawing Graphics' first section in a scroll area, then what the
    /// window does after a page.
    fn page(app: &mut App, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) {
        let input = egui::RawInput { screen_rect: Some(size()), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| app.page_display(ui));
            after_page(ui.ctx());
        });
        out.textures_delta.clear();
    }

    fn goto(ctx: &egui::Context) -> Option<Goto> {
        ctx.data(|d| d.get_temp::<Goto>(goto_id()))
    }

    /// A small F10 catalogue: two tabs for Graphics, one for Controls.
    fn catalog() -> options::Catalog {
        let text = [
            "catalog\t1",
            "tab\tlook.tab.visuals\tVisuals",
            "section\tlook.section.shadows\tShadows",
            "option\tsettings\tlook.section.shadows\tshadow_quality\tstart\t1\tShadow quality\tSharper shadows. Costs frames.",
            "value\t0\tLow",
            "value\t1\tHigh",
            "tab\tlook.tab.audio\tAudio",
            "section\tlook.section.mix\tMix",
            "option\tmenu\tlook.section.mix\tmusic_volume\tnow\t5\tMusic volume\tHow loud the music is.",
            "value\t5\t50%",
            "tab\tlook.tab.controls\tControls",
            "section\tlook.section.keys\tKeys",
            "option\tcontrols\tlook.section.keys\tcamera_shake\tnow\t0\tCamera shake\tShakes the camera.",
            "value\t0\tOff",
        ]
        .join("\n");
        options::parse(&text).expect("a catalogue")
    }

    /// The entry of the V-Sync row.
    fn vsync(app: &App) -> Item {
        app.search_items().into_iter().find(|i| i.title == app.t("vsync")).expect("the V-Sync row")
    }

    fn entry(title: &str, note: &str) -> Item {
        Item::new(GRAPHICS, title, "Graphics".to_owned(), note, "")
    }

    /// Case and accents do not matter, nor the hyphen of a name typed without it.
    #[test]
    fn the_search_folds_case_and_accents() {
        assert_eq!(norm("Resolução"), "resolucao");
        assert_eq!(norm("RESOLUÇÃO DA IMAGEM"), "resolucao da imagem");
        assert_eq!(norm("Größe Übung"), "grosse ubung");
        assert_eq!(norm("Łódź Gęś"), "lodz ges");
        assert_eq!(norm("İstanbul ışık"), "istanbul isik");
        assert_eq!(norm("Ёлка Ещё"), "елка еще");
        // A text already taken apart (a letter and its accent) comes out whole.
        assert_eq!(norm("e\u{301}tat"), "etat");
        assert_eq!(norm("帧率 DLSS"), "帧率 dlss");
        let items = vec![entry("Resolução da imagem", ""), entry("V-Sync", "")];
        assert_eq!(rank(&items, "RESOLUCAO", 8), vec![0]);
        assert_eq!(rank(&items, "resolução", 8), vec![0]);
        assert_eq!(rank(&items, "vsync", 8), vec![1]);
        assert_eq!(rank(&items, "v-sync", 8), vec![1]);
        assert_eq!(rank(&items, "v sync", 8), vec![1]);
        assert!(rank(&items, "vsyncs", 8).is_empty());
    }

    /// Every word typed has to be in the entry, and the title weighs more than the note.
    #[test]
    fn every_word_must_appear_and_the_title_weighs_more() {
        let items = vec![
            entry("V-Sync", "Each frame waits for the screen's refresh."),
            entry("Frame rate cap", "Limits the frames."),
            entry("Exposure", "Brightness of the frame, and its rate of change."),
        ];
        // "frame": the title first, then the notes in the index's order.
        assert_eq!(rank(&items, "frame", 8), vec![1, 0, 2]);
        // Two words: both, anywhere.
        assert_eq!(rank(&items, "rate frame", 8), vec![1, 2]);
        assert_eq!(rank(&items, "  FRAME   refresh ", 8), vec![0]);
        // Nothing typed, or nothing found.
        assert!(rank(&items, "", 8).is_empty());
        assert!(rank(&items, "   ", 8).is_empty());
        assert!(rank(&items, "zzz", 8).is_empty());
        // At most as many as asked.
        assert_eq!(rank(&items, "frame", 2), vec![1, 0]);
    }

    /// The index holds the rows of pages that were never drawn in this run, in the window's
    /// language, and F10's options once the catalogue is here.
    #[test]
    fn the_index_reaches_pages_not_opened() {
        let (dir, mut app, _ctx) = window("index");
        // Home is the page open; Support and Graphics were never drawn.
        app.page = HOME;
        let items = app.search_items();
        let found = rank(&items, "v-sync", 8);
        let first = &items[found[0]];
        assert_eq!((first.page, first.title.as_str()), (GRAPHICS, app.t("vsync")));
        assert_eq!(first.sub, format!("{} \u{203A} {}", app.t("tab_graphics"), app.t("grp_frame")));
        // By its note too ("refresh" is in V-Sync's note), and a word of the note's tip.
        assert!(rank(&items, "refresh", 8).iter().any(|&i| items[i].title == app.t("vsync")));
        let advanced = rank(&items, app.t("prio"), 8);
        assert_eq!(items[advanced[0]].page, SUPPORT);
        // The pages and the headings are entries too.
        assert!(items.iter().any(|i| i.kind == Target::Page && i.page == MODS));
        assert!(items.iter().any(|i| i.kind == Target::Heading && i.title == app.t("grp_status")));
        // The keys of the native controls only while they are on.
        assert!(!items.iter().any(|i| i.title == app.t("kb_jump")));
        // The language of the window is the text's.
        app.lang = Lang::Pt;
        let pt = app.search_items();
        assert!(pt.iter().any(|i| i.title == app.t("vsync") && i.page == GRAPHICS));
        // Typed without the accents of "Resolução de render".
        assert!(rank(&pt, "resolucao", 8).iter().any(|&i| pt[i].page == GRAPHICS && pt[i].title == app.t("resolution")));
        // F10's options, with the tab they are on, once the catalogue is loaded.
        app.lang = Lang::En;
        assert!(!items.iter().any(|i| i.title == "Shadow quality"));
        app.opts.cat = Some((Lang::En, Some(catalog())));
        let items = app.search_items();
        let shadow = &items[rank(&items, "shadow quality", 8)[0]];
        assert_eq!((shadow.page, shadow.open, shadow.kind), (GRAPHICS, Open::Tab(0), Target::Row));
        assert_eq!(shadow.sub, format!("{} \u{203A} {} \u{203A} Visuals", app.t("tab_graphics"), app.t("grp_game_options")));
        // The first sentence of its help is its note, the rest is searched too.
        assert!(rank(&items, "sharper", 8).iter().any(|&i| items[i].title == "Shadow quality"));
        assert!(rank(&items, "costs", 8).iter().any(|&i| items[i].title == "Shadow quality"));
        let music = &items[rank(&items, "music volume", 8)[0]];
        assert_eq!((music.page, music.open), (GRAPHICS, Open::Tab(1)));
        let shake = &items[rank(&items, "camera shake", 8)[0]];
        assert_eq!((shake.page, shake.sub.as_str()), (CONTROLS, format!("{} \u{203A} {}", app.t("tab_controls"), app.t("grp_game_controls")).as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ctrl+K (and Ctrl+F) open the box; Enter does not start the game while it is open; Esc shuts it;
    /// a question or a note over the window keeps it shut.
    #[test]
    fn ctrl_k_opens_the_box_and_enter_does_not_play() {
        let (dir, mut app, ctx) = window("open");
        frame(&mut app, &ctx, Vec::new());
        // Shut, Enter is PLAY, as before.
        assert!(frame(&mut app, &ctx, press(egui::Key::Enter, NONE)));
        assert!(!app.search.open);
        // Ctrl+K opens it.
        assert!(!frame(&mut app, &ctx, press(egui::Key::K, egui::Modifiers::CTRL)));
        assert!(app.search.open);
        frame(&mut app, &ctx, press(egui::Key::A, NONE));
        // Enter is the box's: it does not play, and with nothing typed it does not shut it.
        assert!(!frame(&mut app, &ctx, press(egui::Key::Enter, NONE)));
        assert!(app.search.open);
        assert_eq!(app.page, 1);
        // Esc shuts it (the box having been up for a frame), and PLAY has its Enter back.
        assert!(!frame(&mut app, &ctx, press(egui::Key::Escape, NONE)));
        assert!(!app.search.open);
        assert!(frame(&mut app, &ctx, press(egui::Key::Enter, NONE)));
        // Ctrl+F too.
        frame(&mut app, &ctx, press(egui::Key::F, egui::Modifiers::CTRL));
        assert!(app.search.open);
        app.close_search(&ctx, true);
        // Not over a note.
        app.say("A note.", Kind::Info);
        frame(&mut app, &ctx, press(egui::Key::K, egui::Modifiers::CTRL));
        assert!(!app.search.open);
        // A note that comes while it is open puts it away.
        app.dialogs.clear();
        frame(&mut app, &ctx, press(egui::Key::K, egui::Modifiers::CTRL));
        assert!(app.search.open);
        app.say("A note.", Kind::Info);
        frame(&mut app, &ctx, Vec::new());
        assert!(!app.search.open);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The arrows move the choice (round), Enter goes to it: the page is switched and the row is
    /// asked for; a page is entered without a row.
    #[test]
    fn enter_goes_to_the_result_and_switches_the_page() {
        let (dir, mut app, ctx) = window("go");
        app.page = HOME;
        frame(&mut app, &ctx, press(egui::Key::K, egui::Modifiers::CTRL));
        assert!(app.search.open);
        // Two results for "mods": the page itself first (its title is the word).
        app.search.text = "mods".to_owned();
        frame(&mut app, &ctx, press(egui::Key::ArrowDown, NONE));
        assert_eq!(app.search.selected, 1);
        frame(&mut app, &ctx, press(egui::Key::ArrowUp, NONE));
        assert_eq!(app.search.selected, 0);
        frame(&mut app, &ctx, press(egui::Key::ArrowUp, NONE));
        let results = rank(&app.search.index, "mods", MAX_HITS).len();
        assert_eq!(app.search.selected, results - 1);
        app.search.selected = 0;
        frame(&mut app, &ctx, press(egui::Key::Enter, NONE));
        assert!(!app.search.open);
        assert_eq!(app.page, MODS);
        assert!(goto(&ctx).is_none(), "a page is no row");
        // A row of a page that was never drawn: Enter goes there, and the row is asked for.
        app.page = HOME;
        frame(&mut app, &ctx, press(egui::Key::K, egui::Modifiers::CTRL));
        app.search.text = app.t("vsync").to_owned();
        frame(&mut app, &ctx, press(egui::Key::Enter, NONE));
        assert!(!app.search.open);
        assert_eq!(app.page, GRAPHICS);
        let asked = goto(&ctx).expect("a row to go to");
        assert_eq!((asked.title.as_str(), asked.heading, asked.since), (app.t("vsync"), false, None));
        assert_eq!(asked.fallback.as_deref(), Some(app.t("grp_frame")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What has to be opened is opened: Home's Status group, F10's tab.
    #[test]
    fn going_opens_the_group_it_is_in() {
        let (dir, mut app, ctx) = window("open-groups");
        app.page = SUPPORT;
        app.status_open = false;
        let items = app.search_items();
        let agility = items[rank(&items, app.t("st_agility"), 8)[0]].clone();
        app.go(&ctx, &agility);
        assert_eq!((app.page, app.status_open), (HOME, true));
        assert_eq!(goto(&ctx).map(|g| g.title), Some(app.t("st_agility").to_owned()));
        // The heading of the group is an entry that opens it as well.
        app.status_open = false;
        let status = items.iter().find(|i| i.kind == Target::Heading && i.title == app.t("grp_status")).expect("the heading").clone();
        app.go(&ctx, &status);
        assert!(app.status_open);
        assert!(goto(&ctx).is_some_and(|g| g.heading));
        // F10's tab of the option.
        app.opts.cat = Some((Lang::En, Some(catalog())));
        let items = app.search_items();
        let music = items[rank(&items, "music volume", 8)[0]].clone();
        app.page = HOME;
        app.opts.tab = 0;
        app.go(&ctx, &music);
        assert_eq!((app.page, app.opts.tab), (GRAPHICS, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The row asked for is found as the page draws it: scrolled to and lit, for 1.2 seconds with
    /// animations; without them, until a key or a click.
    #[test]
    fn the_row_is_lit_for_a_moment_and_stays_lit_without_animations() {
        let (dir, mut app, ctx) = window("light");
        // With animations (egui's default time is over 0).
        let row = vsync(&app);
        app.go(&ctx, &row);
        page(&mut app, &ctx, 1.0, Vec::new());
        let lit = goto(&ctx).expect("lit");
        assert_eq!(lit.since, Some(1.0));
        assert!(lit.fades);
        page(&mut app, &ctx, 1.6, Vec::new());
        assert!(goto(&ctx).is_some(), "gone before its time");
        page(&mut app, &ctx, 2.4, Vec::new());
        assert!(goto(&ctx).is_none(), "still there after its time");
        // Without them: no fade, and a key ends it (not the first frame).
        ctx.global_style_mut(|s| s.animation_time = 0.0);
        app.go(&ctx, &row);
        page(&mut app, &ctx, 10.0, Vec::new());
        assert!(goto(&ctx).is_some_and(|g| !g.fades && g.since == Some(10.0)));
        page(&mut app, &ctx, 20.0, Vec::new());
        assert!(goto(&ctx).is_some(), "ended by time, with no animations");
        page(&mut app, &ctx, 21.0, press(egui::Key::A, NONE));
        assert!(goto(&ctx).is_none(), "a key did not end it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A row that is not drawn (off on this PC) is not waited for: after a few frames the heading
    /// above it is gone to instead; a heading not drawn either is given up.
    #[test]
    fn a_row_not_drawn_falls_back_to_its_heading() {
        let (dir, mut app, ctx) = window("fallback");
        set_goto(&ctx, Goto { title: "No such row".to_owned(), heading: false, fallback: Some(app.t("grp_frame").to_owned()), since: None, misses: 0, fades: false });
        for n in 0..3 {
            page(&mut app, &ctx, f64::from(n), Vec::new());
        }
        let now = goto(&ctx).expect("the heading is asked for");
        assert_eq!((now.title.as_str(), now.heading), (app.t("grp_frame"), true));
        page(&mut app, &ctx, 4.0, Vec::new());
        assert!(goto(&ctx).is_some_and(|g| g.since.is_some()), "the heading was not found");
        // Not even a heading: dropped.
        ctx.data_mut(|d| d.remove_temp::<Goto>(goto_id()));
        set_goto(&ctx, Goto { title: "No such heading".to_owned(), heading: true, fallback: None, since: None, misses: 0, fades: false });
        for n in 0..3 {
            page(&mut app, &ctx, 10.0 + f64::from(n), Vec::new());
        }
        assert!(goto(&ctx).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The table of rows is the pages': every row a page draws is in the index, under the heading it
    /// is drawn under, and every row of the index that is here is drawn by its page.
    #[test]
    fn every_row_the_pages_draw_is_in_the_index_and_back() {
        let (dir, mut app, ctx) = window("pages");
        app.status_open = true;
        let all = app.items_with(&|_| true);
        let here = app.search_items();
        type Draw = fn(&mut App, &mut egui::Ui);
        let pages: [(usize, Draw); 5] =
            [(HOME, App::page_home), (GRAPHICS, App::page_graphics), (CONTROLS, App::page_controls), (MODS, App::page_game_mods), (SUPPORT, App::page_support)];
        for (page, draw) in pages {
            ctx.data_mut(|d| d.remove_temp::<Vec<(bool, String)>>(drawn_id()));
            let input = egui::RawInput { screen_rect: Some(size()), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| draw(&mut app, ui));
            out.textures_delta.clear();
            let drawn = ctx.data(|d| d.get_temp::<Vec<(bool, String)>>(drawn_id())).unwrap_or_default();
            // Each row with the last heading drawn before it.
            let mut section = String::new();
            let mut rows: Vec<(String, String)> = Vec::new();
            for (heading, title) in drawn {
                if heading {
                    section = title;
                } else {
                    rows.push((section.clone(), title));
                }
            }
            assert!(!rows.is_empty(), "page {page} drew no row that the search knows");
            for (section, title) in &rows {
                assert!(
                    all.iter().any(|i| i.kind == Target::Row && i.page == page && i.title == *title && i.section == *section),
                    "page {page}: \"{title}\" under {section:?} is drawn and not in the index"
                );
            }
            for item in here.iter().filter(|i| i.kind == Target::Row && i.page == page) {
                assert!(rows.iter().any(|(s, t)| *t == item.title && *s == item.section), "page {page}: \"{}\" is in the index and not drawn", item.title);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Support's "Other versions" is always in the index; "Back to the previous version" only with
    /// a version of before to go back to (as the card draws it).
    #[test]
    fn the_back_row_is_in_the_index_only_with_a_version_of_before() {
        let (dir, mut app, _ctx) = window("back-row");
        app.root.version = "1.9.9".to_owned();
        let has = |app: &App, key: &str| app.search_items().iter().any(|i| i.kind == Target::Row && i.page == SUPPORT && i.title == app.t(key));
        assert!(has(&app, "upd_versions") && !has(&app, "upd_back"));
        app.s.set("prev_version", "1.9.8");
        assert!(has(&app, "upd_back"));
        app.s.set("prev_version", "1.9.9");
        assert!(!has(&app, "upd_back"), "the version here is no version of before");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A row that sets a choice of `launcher.ini` names one the launcher keeps, once: the list of the
    /// changed options and an import's question are made from these.
    #[test]
    fn every_row_that_sets_a_choice_names_a_choice_the_launcher_keeps_once() {
        let mut seen: Vec<&str> = Vec::new();
        for r in ROWS.iter().filter(|r| !r.setting.is_empty()) {
            assert!(crate::settings::default_of(r.setting).is_some(), "{} sets {}, which launcher.ini does not keep", r.title, r.setting);
            assert!(!seen.contains(&r.setting), "{} is set by two rows", r.setting);
            seen.push(r.setting);
        }
        assert!(seen.len() > 40, "{}", seen.len());
        assert_eq!(title_of("vsync"), Some("vsync"));
        assert_eq!(title_of("frame_rate"), Some("rate"));
        assert_eq!(title_of("game_dir"), None);
        assert_eq!(title_of(""), None);
    }

    /// The index says which of its entries are an option with a default to go back to: a row that
    /// sets a choice, an option of F10; not a button, a folder, a page or a heading.
    #[test]
    fn the_index_says_which_entries_are_options_with_a_default() {
        let (dir, mut app, _ctx) = window("source");
        app.opts.cat = Some((Lang::En, Some(catalog())));
        let items = app.search_items();
        let source = |title: &str| items.iter().find(|i| i.title == title && i.kind == Target::Row).map(|i| i.source.clone());
        assert_eq!(source(app.t("vsync")), Some(Source::Setting("vsync")));
        assert_eq!(source("Shadow quality"), Some(Source::Game(options::Store::Settings, "shadow_quality".into())));
        assert_eq!(source("Music volume"), Some(Source::Game(options::Store::Menu, "music_volume".into())));
        assert_eq!(source("Camera shake"), Some(Source::Game(options::Store::Controls, "camera_shake".into())));
        assert_eq!(source(app.t("t_zip")), Some(Source::None));
        assert_eq!(source(app.t("game_folder")), Some(Source::None));
        assert!(items.iter().filter(|i| i.kind != Target::Row).all(|i| i.source == Source::None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every text the table names is there, and the pages are in the order of `PAGES`.
    #[test]
    fn the_table_names_texts_that_exist() {
        for (page, id) in [(HOME, "home"), (GRAPHICS, "graphics"), (CONTROLS, "controls"), (MODS, "game_mods"), (SUPPORT, "support")] {
            assert_eq!(PAGES[page].0, id);
        }
        let english = |key: &str| crate::texts::find(Lang::En, key).is_some();
        for r in ROWS {
            assert!(r.page < PAGES.len() && english(r.title), "{}", r.title);
            assert!(r.note.is_empty() || english(r.note), "{}", r.note);
            assert!(r.section.is_empty() || SECTIONS.iter().any(|s| s.0 == r.page && s.1 == r.section), "{}'s heading {}", r.title, r.section);
        }
        for (page, key, _) in SECTIONS {
            assert!(*page < PAGES.len() && english(key), "{key}");
        }
        for (_, section, title, note) in WIDE {
            assert!(english(section) && english(title) && english(note), "{title}");
        }
        for f in &keymap::FUNCTIONS {
            assert!(english(&format!("kb_{}", f.id)), "{}", f.id);
        }
        for lang in Lang::ALL {
            for key in ["search_hint", "search_none", "search_open", "search_tip"] {
                assert!(crate::texts::find(lang, key).is_some_and(|t| !t.is_empty()), "{}: {key}", lang.code());
            }
        }
    }
}
