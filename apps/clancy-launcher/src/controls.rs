//! The keys of the layer's own `controls.ini`, as `clancy.exe` lists and writes them (the Controls
//! page's "Clancy's keys"): `controls-catalog` gives the actions, their keys now, the layouts
//! (profiles), the names of keys, the keys no action may take and the keys bound outside the
//! actions; `controls-set` and `controls-reset` change them, with the same rules as the game's menu
//! (F10), so that the launcher and F10 never differ. The launcher writes no key itself.
//!
//! Not to be mixed with [`crate::keymap`], the key editor of the native keyboard and mouse mod in
//! the game's folder: that one is a mod's file, this one the layer's.
//!
//! Everything here that reads or builds text takes the text (or gives it back), so that it is tried
//! with strings; only [`exec`] runs the program, with the environment and the folder of the game's
//! own start ([`crate::play::helper_environment`]): the commands find the file as the game does.

use std::ffi::OsString;

use eframe::egui;

use crate::paths::Layer;

/// The catalogue's format this launcher reads (`controls <n>`, its first line).
const FORMAT: &str = "1";

/// How long a command of `clancy.exe` may take before it is ended (a stuck one must not leave the
/// page waiting for ever).
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(15);

/// The most bytes kept of what a command writes, on each stream.
const MAX_OUTPUT: usize = 1 << 20;

/// The most lines of a catalogue read (this version's has a few hundred).
const MAX_LINES: usize = 2000;

/// What a command that did not end in [`DEADLINE`] fails with: the launcher's own code (no
/// `error` line of the runtime's), said by its own words.
pub const TIMEOUT: &str = "timeout";

/// The layout (profile) that keeps every key as it is: the others replace all of them.
pub const CUSTOM: &str = "custom";

/// The layout whose keys `controls-reset` gives under Custom.
pub const CLASSIC: &str = "classic";

/// What an action with no key is written as.
pub const NONE: &str = "none";

/// What `controls-reset` takes for every action.
pub const ALL: &str = "all";

/// The most keys a row shows (the others are counted).
pub const SHOWN_KEYS: usize = 2;

/// The codes of the `error` lines, fixed by the runtime: the launcher says each in its own words.
pub mod codes {
    pub const BAD_ARGUMENT: &str = "bad_argument";
    pub const UNKNOWN_ACTION: &str = "unknown_action";
    pub const UNKNOWN_KEY: &str = "unknown_key";
    pub const NO_KEY: &str = "no_key";
    pub const RESERVED: &str = "reserved";
    pub const UNKNOWN_PROFILE: &str = "unknown_profile";
    pub const READ: &str = "read";
    pub const READONLY: &str = "readonly";
    pub const WRITE: &str = "write";
    pub const CONFIG: &str = "config";

    pub const ALL: [&str; 10] = [BAD_ARGUMENT, UNKNOWN_ACTION, UNKNOWN_KEY, NO_KEY, RESERVED, UNKNOWN_PROFILE, READ, READONLY, WRITE, CONFIG];
}

/// The text key of an error's code (`ck_err_<code>`); `None` for a code this launcher does not know
/// (its English reason is said then).
pub fn text_key(code: &str) -> Option<String> {
    if code == TIMEOUT {
        return Some("ck_timeout".to_owned());
    }
    codes::ALL.contains(&code).then(|| format!("ck_err_{code}"))
}

/// An action's or a layout's id as the runtime writes them (`[a-z0-9_]+`).
fn is_id(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A key's name as the catalogue lists them (`[A-Za-z0-9_]+`).
fn is_key_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The text key of a key bound outside the actions (a `fixed` id), for a conflict's words; `None`
/// for an id this launcher does not know (the id is said then).
pub fn fixed_text_key(id: &str) -> Option<&'static str> {
    Some(match id {
        "pause" => "ck_fixed_pause",
        "map" => "ck_fixed_map",
        "confirm" => "ck_fixed_confirm",
        "cancel" => "ck_fixed_cancel",
        "melee" => "ck_fixed_melee",
        "hotkey_on_foot" => "ck_fixed_on_foot",
        "hotkey_mouse_capture" => "ck_fixed_mouse",
        "hotkey_auto_center" => "ck_fixed_center",
        "hotkey_sensitivity_down" | "hotkey_sensitivity_up" => "ck_fixed_sens",
        _ if id.starts_with("digit_dpad_") => "ck_fixed_dpad",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub id: String,
    pub title: String,
}

/// An action of the game and the keys its built-in default gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: String,
    pub section: String,
    pub name: String,
    pub help: String,
    pub builtin: Vec<String>,
}

/// A name `controls-set` takes for a key, and the others it knows it by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyName {
    pub name: String,
    pub aliases: Vec<String>,
}

/// Keys bound outside the actions (the file's pause, map, confirm, cancel and melee, the D-pad's
/// digits, the layer's own F5, F6, F8, `[` and `]`): no action edits them, a conflict may name them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fixed {
    pub id: String,
    /// Its keys (kept as given: a conflict names the key it is about).
    #[allow(dead_code)]
    pub keys: Vec<String>,
}

/// An action and another action (or a [`Fixed`] id) on the same key where both act.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub key: String,
    pub other: String,
    pub keyname: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    /// The `controls.ini` the game reads (kept as given; not shown).
    #[allow(dead_code)]
    pub file: String,
    pub current_profile: String,
    pub profiles: Vec<Profile>,
    pub sections: Vec<Section>,
    pub bindings: Vec<Binding>,
    /// What each layout gives each action: the layout, the action, its keys.
    pub presets: Vec<(String, String, Vec<String>)>,
    /// The keys each action has now, the layout already applied.
    pub current: Vec<(String, Vec<String>)>,
    pub keynames: Vec<KeyName>,
    /// The keys no action may take (Mouse1, Mouse2, F9, F10).
    pub reserved: Vec<String>,
    pub fixed: Vec<Fixed>,
    pub conflicts: Vec<Conflict>,
}

/// A list of keys as the catalogue and `controls-set` write it: comma separated, `none` (or
/// nothing) for no key.
pub fn split_keys(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case(NONE)).map(str::to_owned).collect()
}

/// [`split_keys`] the other way: `none` for no key.
pub fn join_keys(keys: &[String]) -> String {
    if keys.is_empty() { NONE.to_owned() } else { keys.join(",") }
}

/// A key's name compared with another: any case, without underscores or spaces.
fn same_name(name: &str) -> String {
    name.chars().filter(|c| !matches!(c, '_' | ' ')).flat_map(char::to_uppercase).collect()
}

/// Whether two lists name the same keys, in any order and any case.
fn same_keys(a: &[String], b: &[String]) -> bool {
    let sorted = |l: &[String]| {
        let mut v: Vec<String> = l.iter().map(|k| same_name(k)).collect();
        v.sort();
        v.dedup();
        v
    };
    sorted(a) == sorted(b)
}

/// `clancy.exe controls-catalog`'s text; `None` when it is not one (an older `clancy.exe`, another
/// format, no action). Lines of other kinds (the D3D12 runtime's) are passed over; a byte order
/// mark is taken off, and no more than [`MAX_LINES`] lines are read.
pub fn parse(text: &str) -> Option<Catalog> {
    let mut cat = Catalog::default();
    let mut format = None;
    for line in text.trim_start_matches('\u{feff}').lines().take(MAX_LINES) {
        let f: Vec<&str> = line.trim_start_matches('\u{feff}').trim_end_matches('\r').split('\t').collect();
        match f.as_slice() {
            ["controls", n] => format = Some(n.trim()),
            ["file", path] => cat.file = (*path).to_owned(),
            ["current_profile", id] => cat.current_profile = id.trim().to_owned(),
            ["profile", id, name, ..] => cat.profiles.push(Profile { id: id.trim().to_owned(), name: (*name).to_owned() }),
            ["section", id, title] => cat.sections.push(Section { id: id.trim().to_owned(), title: (*title).to_owned() }),
            ["binding", key, section, name, rest @ ..] => {
                let key = key.trim();
                if !key.is_empty() && !cat.bindings.iter().any(|b| b.key == key) {
                    cat.bindings.push(Binding {
                        key: key.to_owned(),
                        section: section.trim().to_owned(),
                        name: (*name).to_owned(),
                        help: rest.first().map_or_else(String::new, |h| (*h).to_owned()),
                        builtin: rest.get(1).map_or_else(Vec::new, |k| split_keys(k)),
                    });
                }
            }
            ["preset", profile, key, keys] => cat.presets.push((profile.trim().to_owned(), key.trim().to_owned(), split_keys(keys))),
            ["current", key, keys] => {
                let key = key.trim();
                let list = split_keys(keys);
                match cat.current.iter_mut().find(|(k, _)| k.as_str() == key) {
                    Some(slot) => slot.1 = list,
                    None => cat.current.push((key.to_owned(), list)),
                }
            }
            // The other names as a field each (or as one field of commas).
            ["keyname", name, aliases @ ..] => {
                let aliases = aliases.iter().flat_map(|a| a.split(',')).map(str::trim).filter(|a| !a.is_empty()).map(str::to_owned).collect();
                cat.keynames.push(KeyName { name: name.trim().to_owned(), aliases });
            }
            ["reserved", key, ..] if !key.trim().is_empty() => cat.reserved.push(key.trim().to_owned()),
            ["fixed", id, rest @ ..] if !id.trim().is_empty() => {
                cat.fixed.push(Fixed { id: id.trim().to_owned(), keys: rest.first().map_or_else(Vec::new, |k| split_keys(k)) });
            }
            ["conflict", key, other, keyname] => cat.conflicts.push(Conflict { key: key.trim().to_owned(), other: other.trim().to_owned(), keyname: keyname.trim().to_owned() }),
            _ => {}
        }
    }
    (format == Some(FORMAT) && !cat.bindings.is_empty()).then_some(cat)
}

impl Catalog {
    pub fn binding(&self, key: &str) -> Option<&Binding> {
        self.bindings.iter().find(|b| b.key == key)
    }

    /// The keys `key` has now (none for an action that is not listed or has none).
    pub fn keys_of(&self, key: &str) -> Vec<String> {
        self.current.iter().find(|(k, _)| k == key).map_or_else(Vec::new, |(_, keys)| keys.clone())
    }

    /// The layout whose keys `controls-reset` gives: the one in use, Classic's under Custom.
    pub fn reset_profile(&self) -> &str {
        if self.current_profile.is_empty() || self.current_profile == CUSTOM { CLASSIC } else { &self.current_profile }
    }

    /// The keys `controls-reset` gives `key`: its layout's ([`Self::reset_profile`]), else its
    /// built-in ones.
    pub fn reset_keys(&self, key: &str) -> Vec<String> {
        let profile = self.reset_profile();
        self.presets
            .iter()
            .find(|(p, k, _)| p == profile && k == key)
            .map(|(_, _, keys)| keys.clone())
            .or_else(|| self.binding(key).map(|b| b.builtin.clone()))
            .unwrap_or_default()
    }

    /// Whether `key` has the keys a reset would give it (its Reset has nothing to do).
    pub fn is_default(&self, key: &str) -> bool {
        same_keys(&self.keys_of(key), &self.reset_keys(key))
    }

    /// What else is on `key`'s keys where both act: the other action or fixed id, and the key.
    pub fn conflicts_of(&self, key: &str) -> Vec<(&str, &str)> {
        self.conflicts
            .iter()
            .filter_map(|c| {
                if c.key == key {
                    Some((c.other.as_str(), c.keyname.as_str()))
                } else if c.other == key {
                    Some((c.key.as_str(), c.keyname.as_str()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Whether `id` is a key bound outside the actions (a conflict with it is not another action's).
    pub fn is_fixed(&self, id: &str) -> bool {
        self.fixed.iter().any(|f| f.id == id)
    }

    /// The name of a layout, its id where the catalogue does not name it.
    pub fn profile_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.profiles.iter().find(|p| p.id == id).map_or(id, |p| p.name.as_str())
    }

    /// The actions by section, in the catalogue's order of sections; those of a section it does not
    /// list come last, with no title.
    pub fn groups(&self) -> Vec<(&str, Vec<&Binding>)> {
        let mut out: Vec<(&str, Vec<&Binding>)> = Vec::new();
        for s in &self.sections {
            let list: Vec<&Binding> = self.bindings.iter().filter(|b| b.section == s.id).collect();
            if !list.is_empty() {
                out.push((s.title.as_str(), list));
            }
        }
        let rest: Vec<&Binding> = self.bindings.iter().filter(|b| !self.sections.iter().any(|s| s.id == b.section)).collect();
        if !rest.is_empty() {
            out.push(("", rest));
        }
        out
    }

    /// The name `controls-set` takes for a key called `name` (by its own name or by one of the
    /// aliases the catalogue lists).
    pub fn canonical(&self, name: &str) -> Option<&str> {
        let want = same_name(name);
        self.keynames.iter().find(|k| same_name(&k.name) == want || k.aliases.iter().any(|a| same_name(a) == want)).map(|k| k.name.as_str())
    }

    /// The first of `names` the catalogue knows, by its canonical name.
    pub fn resolve(&self, names: &[String]) -> Option<String> {
        names.iter().find_map(|n| self.canonical(n)).map(str::to_owned)
    }

    /// The reserved key `name` is (by the catalogue's name for it, any alias), if it is one.
    pub fn reserved_as(&self, name: &str) -> Option<String> {
        let want = self.canonical(name).map_or_else(|| same_name(name), same_name);
        self.reserved.iter().find(|r| same_name(r) == want || self.canonical(r).is_some_and(|c| same_name(c) == want)).cloned()
    }
}

/// What a switch to another layout does: nothing (it is the one in use), keeps every key (Custom),
/// or replaces them all (Classic, Modern), which is asked about first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Same,
    Keeps,
    Replaces,
}

pub fn switch(cat: &Catalog, target: &str) -> Switch {
    if target == cat.current_profile {
        Switch::Same
    } else if target == CUSTOM {
        Switch::Keeps
    } else {
        Switch::Replaces
    }
}

/// What a frame's input means to the key editor waiting for a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capture {
    /// Nothing pressed (the left button stays the window's: it clicks None and Cancel, and is
    /// reserved anyway).
    Nothing,
    /// Esc: given up.
    Cancel,
    /// A key no action may take, by the catalogue's name.
    Reserved(String),
    /// A key the game has no name for.
    Unknown,
    /// The key, by the name `controls-set` takes.
    Key(String),
}

/// Whether `key` is Shift, Ctrl, Alt or a Windows key: taken only as it is let go, and only where
/// nothing else was pressed meanwhile (Alt+Tab is no Alt).
fn is_modifier(key: egui::Key) -> bool {
    use egui::Key as K;
    matches!(key, K::ShiftLeft | K::ShiftRight | K::ControlLeft | K::ControlRight | K::AltLeft | K::AltRight | K::SuperLeft | K::SuperRight)
}

/// Whether a press came with a modifier held: a combination, which no action's key can be.
fn combined(m: &egui::Modifiers) -> bool {
    m.alt || m.ctrl || m.shift || m.command || m.mac_cmd
}

/// The first key or button pressed in `events` (a key held and repeating is not a new press), as
/// [`Capture`] says it. A modifier is `pending` from its press (kept between frames by the
/// caller) and taken at its release, unless anything else was pressed in between.
pub fn capture(cat: &Catalog, events: &[egui::Event], pending: &mut Option<egui::Key>) -> Capture {
    for e in events {
        let names = match e {
            egui::Event::Key { key: egui::Key::Escape, pressed: true, .. } => {
                *pending = None;
                return Capture::Cancel;
            }
            egui::Event::Key { key, pressed: true, repeat: false, .. } if is_modifier(*key) => {
                // A second modifier while one is down: a combination, neither is taken.
                *pending = if pending.is_some() { None } else { Some(*key) };
                continue;
            }
            egui::Event::Key { key, pressed: false, .. } if is_modifier(*key) => {
                if *pending != Some(*key) {
                    continue;
                }
                *pending = None;
                key_names(*key)
            }
            egui::Event::Key { pressed: true, repeat: false, modifiers, .. } if combined(modifiers) => {
                *pending = None;
                continue;
            }
            egui::Event::Key { key, pressed: true, repeat: false, .. } => {
                *pending = None;
                key_names(*key)
            }
            egui::Event::PointerButton { button, pressed: true, modifiers, .. } if *button != egui::PointerButton::Primary => {
                *pending = None;
                if combined(modifiers) {
                    continue;
                }
                pointer_names(*button)
            }
            _ => continue,
        };
        if let Some(reserved) = names.iter().find_map(|n| cat.reserved_as(n)) {
            return Capture::Reserved(reserved);
        }
        return match cat.resolve(&names) {
            Some(name) => Capture::Key(name),
            None => Capture::Unknown,
        };
    }
    Capture::Nothing
}

/// The names the game may know a key by, the likeliest first (the catalogue's `keyname` lines say
/// which of them it has). None for a key the game has no name for (the shifted symbols, the browser,
/// media and launch keys, the Windows keys, F25 and on).
pub fn key_names(key: egui::Key) -> Vec<String> {
    use egui::Key as K;
    let fixed: &[&str] = match key {
        K::Space => &["SPACE", "SPACEBAR"],
        K::Enter => &["ENTER", "RETURN"],
        K::Tab => &["TAB"],
        K::Backspace => &["BACKSPACE", "BACK"],
        K::Insert => &["INSERT", "INS"],
        K::Delete => &["DELETE", "DEL"],
        K::Home => &["HOME"],
        K::End => &["END"],
        K::PageUp => &["PAGEUP", "PGUP", "PRIOR"],
        K::PageDown => &["PAGEDOWN", "PGDN", "NEXT"],
        K::ArrowUp => &["UP", "ARROW_UP", "UPARROW"],
        K::ArrowDown => &["DOWN", "ARROW_DOWN", "DOWNARROW"],
        K::ArrowLeft => &["LEFT", "ARROW_LEFT", "LEFTARROW"],
        K::ArrowRight => &["RIGHT", "ARROW_RIGHT", "RIGHTARROW"],
        K::Comma => &["COMMA"],
        K::Period => &["PERIOD", "DOT"],
        K::Slash => &["SLASH"],
        K::Backslash => &["BACKSLASH"],
        K::Semicolon => &["SEMICOLON"],
        K::Quote => &["QUOTE"],
        K::OpenBracket => &["LBRACKET"],
        K::CloseBracket => &["RBRACKET"],
        K::Backtick => &["GRAVE", "TILDE"],
        K::Minus => &["MINUS"],
        K::Equals => &["EQUALS", "PLUS"],
        K::CapsLock => &["CAPSLOCK", "CAPS"],
        K::NumLock => &["NUMLOCK"],
        K::ScrollLock => &["SCROLLLOCK", "SCROLL"],
        K::PrintScreen => &["PRINTSCREEN", "SNAPSHOT"],
        K::Pause => &["PAUSE", "BREAK"],
        K::ShiftLeft => &["LSHIFT", "LEFT_SHIFT", "SHIFT"],
        K::ShiftRight => &["RSHIFT", "RIGHT_SHIFT", "SHIFT"],
        K::ControlLeft => &["LCTRL", "LEFT_CTRL", "CTRL"],
        K::ControlRight => &["RCTRL", "RIGHT_CTRL", "CTRL"],
        K::AltLeft => &["LALT", "LEFT_ALT", "ALT"],
        K::AltRight => &["RALT", "RIGHT_ALT", "ALT"],
        _ => &[],
    };
    if !fixed.is_empty() {
        return fixed.iter().map(|n| (*n).to_owned()).collect();
    }
    // Letters, digits and F1 to F24 are their own names.
    let name = key.name();
    let bytes = name.as_bytes();
    if bytes.len() == 1 && (bytes[0].is_ascii_uppercase() || bytes[0].is_ascii_digit()) {
        return vec![name.to_owned()];
    }
    if let Some(n) = name.strip_prefix('F').and_then(|r| r.parse::<u8>().ok())
        && (1..=24).contains(&n)
    {
        return vec![name.to_owned()];
    }
    Vec::new()
}

/// The names the game may know a mouse button by.
pub fn pointer_names(button: egui::PointerButton) -> Vec<String> {
    let (n, alias) = match button {
        egui::PointerButton::Primary => (1, "LMB"),
        egui::PointerButton::Secondary => (2, "RMB"),
        egui::PointerButton::Middle => (3, "MMB"),
        egui::PointerButton::Extra1 => (4, "XBUTTON1"),
        egui::PointerButton::Extra2 => (5, "XBUTTON2"),
    };
    vec![format!("MOUSE{n}"), alias.to_owned()]
}

/// A key's name as its cap shows it: `Mouse4` is "Mouse 4", the others as the game names them.
pub fn cap(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    match upper.strip_prefix("MOUSE") {
        Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => format!("Mouse {n}"),
        _ => name.to_owned(),
    }
}

/// What the player asks of `clancy.exe` to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Keys for actions (an action and its keys; none for no key).
    Keys(Vec<(String, Vec<String>)>),
    /// A layout in use.
    Profile(String),
    /// An action (or [`ALL`]) back to its default.
    Reset(String),
}

/// A command's start: the language of its words (before the command; `pt` is asked as `pt-BR`),
/// the command, the data folder (as the path it is, not as text).
fn command(code: &str, name: &str, data: &std::path::Path) -> Vec<OsString> {
    vec!["--lang".into(), crate::options::clancy_language(code).into(), name.into(), "--data".into(), data.as_os_str().to_owned()]
}

/// `controls-set`'s arguments: the language of its errors, where the data is, the keys of
/// actions, a layout.
pub fn set_args(code: &str, data: &std::path::Path, keys: &[(String, Vec<String>)], profile: Option<&str>) -> Vec<OsString> {
    let mut args = command(code, "controls-set", data);
    for (key, list) in keys {
        args.push(format!("{key}={}", join_keys(list)).into());
    }
    if let Some(id) = profile {
        args.push(format!("profile={id}").into());
    }
    args
}

/// `controls-reset`'s arguments: the language of its errors, where the data is, the action (or
/// [`ALL`]).
pub fn reset_args(code: &str, data: &std::path::Path, target: &str) -> Vec<OsString> {
    let mut args = command(code, "controls-reset", data);
    args.push(target.into());
    args
}

/// `controls-catalog`'s arguments, the words in the launcher's language `code`.
pub fn catalog_args(code: &str, data: &std::path::Path) -> Vec<OsString> {
    command(code, "controls-catalog", data)
}

impl Edit {
    /// Whether every id and key name in it is one the runtime writes (`[a-z0-9_]+` for actions and
    /// layouts, `[A-Za-z0-9_]+` for keys): nothing else goes on a command line.
    pub fn valid(&self) -> bool {
        match self {
            Edit::Keys(keys) => !keys.is_empty() && keys.iter().all(|(action, list)| is_id(action) && list.iter().all(|k| is_key_name(k))),
            Edit::Profile(id) | Edit::Reset(id) => is_id(id),
        }
    }

    /// The whole command line of this write, the errors' words in the launcher's language `code`;
    /// `None` where it is not [`Self::valid`].
    pub fn args(&self, code: &str, data: &std::path::Path) -> Option<Vec<OsString>> {
        if !self.valid() {
            return None;
        }
        Some(match self {
            Edit::Keys(keys) => set_args(code, data, keys, None),
            Edit::Profile(id) => set_args(code, data, &[], Some(id)),
            Edit::Reset(target) => reset_args(code, data, target),
        })
    }
}

/// A line `error<TAB><action or -><TAB><code><TAB><reason in English>` of a command: the action
/// (empty where it is none in particular: `-`, `profile`), the code ([`codes`]) and the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlError {
    pub action: String,
    pub code: String,
    pub reason: String,
}

impl ControlError {
    /// A failure with no line of the agreed shape (the program not started, or another answer).
    fn other(reason: impl Into<String>) -> ControlError {
        ControlError { action: String::new(), code: String::new(), reason: reason.into() }
    }
}

/// The `error` lines of `text`.
pub fn errors_in(text: &str) -> Vec<ControlError> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            let (action, code, reason) = match f.as_slice() {
                ["error", action, code, reason, ..] => (*action, *code, *reason),
                ["error", action, code] => (*action, *code, ""),
                _ => return None,
            };
            let action = action.trim();
            let action = if action == "-" { "" } else { action };
            Some(ControlError { action: action.to_owned(), code: code.trim().to_owned(), reason: reason.trim().to_owned() })
        })
        .collect()
}

/// The failures of a command that ended badly: its `error` lines (either stream), else the first
/// words it gave.
fn failures(stdout: &str, stderr: &str) -> Vec<ControlError> {
    let mut errors = errors_in(stdout);
    errors.extend(errors_in(stderr));
    if errors.is_empty() {
        let said = stderr.lines().chain(stdout.lines()).map(str::trim).find(|l| !l.is_empty() && !l.starts_with("D3D12 runtime")).unwrap_or("");
        errors.push(ControlError::other(said));
    }
    errors
}

/// How a write ended: done (the layout in use after it, empty where it was not said), or why not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done(String),
    Failed(Vec<ControlError>),
}

/// A write's end from what the program did: its exit (0 is done), what it wrote and what it
/// complained of.
pub fn outcome(success: bool, stdout: &str, stderr: &str) -> Outcome {
    if !success {
        return Outcome::Failed(failures(stdout, stderr));
    }
    let profile = stdout.lines().find_map(|l| l.trim_end_matches('\r').strip_prefix("current_profile\t")).map_or_else(String::new, |p| p.trim().to_owned());
    Outcome::Done(profile)
}

/// The errors as lines for the player: the action's name where the catalogue has it (never a raw
/// id: `profile`, one it does not list), then the launcher's words for the code (`words`, from
/// [`text_key`]), its English reason only where the code is not one it knows; empty where there is
/// nothing to say.
pub fn describe(errors: &[ControlError], cat: Option<&Catalog>, words: &dyn Fn(&str) -> Option<&'static str>) -> String {
    errors
        .iter()
        .filter_map(|e| {
            let said = words(e.code.as_str()).map_or_else(|| e.reason.trim().to_owned(), str::to_owned);
            let name = cat.and_then(|c| c.binding(&e.action)).map_or("", |b| b.name.as_str());
            match (name.is_empty(), said.is_empty()) {
                (_, true) => None,
                (true, false) => Some(said),
                (false, false) => Some(format!("{name}: {said}")),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs `layer`'s `clancy.exe` with `args`, in the game's folder and environment (`env`, from
/// [`crate::play::helper_environment`]): whether it ended well, what it wrote and what it
/// complained of (at most [`MAX_OUTPUT`] bytes of each); `Err` when it could not be started, or
/// [`TIMEOUT`] when it was ended after [`DEADLINE`]. Not for the window's thread.
pub fn exec(layer: &Layer, env: &[(String, String)], args: &[OsString]) -> Result<(bool, String, String), String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new(&layer.exe);
    cmd.args(args).current_dir(&layer.home).creation_flags(0x0800_0000);
    crate::play::with_environment(&mut cmd, env);
    let out = crate::paths::helper_output_within(&mut cmd, DEADLINE, MAX_OUTPUT)
        .map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { TIMEOUT.to_owned() } else { e.to_string() })?;
    Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
}

/// [`exec`]'s failure to start or to end as an error line: the timeout by its own code.
fn not_run(e: String) -> ControlError {
    if e == TIMEOUT { ControlError { action: String::new(), code: TIMEOUT.to_owned(), reason: e } } else { ControlError::other(e) }
}

/// The catalogue as `layer`'s `clancy.exe` gives it, in the launcher's language `code`; why not
/// (no line at all where it gave no catalogue and no error: an older `clancy.exe`).
pub fn load(layer: &Layer, env: &[(String, String)], code: &str) -> Result<Catalog, Vec<ControlError>> {
    match exec(layer, env, &catalog_args(code, &layer.data)) {
        Ok((true, out, _)) => parse(&out).ok_or_else(Vec::new),
        Ok((false, out, err)) => Err(failures(&out, &err)),
        Err(e) => Err(vec![not_run(e)]),
    }
}

/// A write, run: how it ended (one not [`Edit::valid`] is not run).
// The tests write through a stand-in (`send_keys`), never this.
#[cfg_attr(test, allow(dead_code))]
pub fn run(layer: &Layer, env: &[(String, String)], edit: &Edit, code: &str) -> Outcome {
    let Some(args) = edit.args(code, &layer.data) else {
        return Outcome::Failed(vec![ControlError::other("")]);
    };
    match exec(layer, env, &args) {
        Ok((ok, out, err)) => outcome(ok, &out, &err),
        Err(e) => Outcome::Failed(vec![not_run(e)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texts::{Lang, find};
    use std::path::Path;

    /// A catalogue as the runtime writes it (its format 1), noise before it.
    const SAMPLE: &str = "D3D12 runtime: asking Windows for SDK version 616\n\
        controls\t1\n\
        file\tD:\\Clancy\\data\\7952987A\\controls.ini\n\
        current_profile\tcustom\n\
        profile\tclassic\tClassic PC\t1\n\
        profile\tmodern\tModern PC\t0\n\
        profile\tcustom\tCustom\t0\n\
        section\ton_foot\tOn foot\n\
        section\tvehicle\tVehicles\n\
        binding\tjump\ton_foot\tJump\tJump or climb.\tSpace\t\n\
        binding\tcrouch\ton_foot\tCrouch\tCrouch or take cover.\tLCtrl\tduck,cover_key\n\
        binding\tsprint\ton_foot\tSprint\tHold to run.\tLShift\t\n\
        binding\thorn\tvehicle\tHorn\tHonk the horn.\tH\t\n\
        binding\tradio\tmenus\tRadio\tThe radio wheel.\tQ\t\n\
        preset\tclassic\tjump\tSpace\n\
        preset\tclassic\tcrouch\tLCtrl\n\
        preset\tmodern\tjump\tSpace\n\
        preset\tmodern\tcrouch\tC\n\
        current\tjump\tSpace\n\
        current\tcrouch\tC, LCtrl\n\
        current\tsprint\tnone\n\
        current\thorn\tH\n\
        current\tradio\tP\n\
        keyname\tA\n\
        keyname\tC\n\
        keyname\t0\n\
        keyname\tSpace\tSPACE\tSPACEBAR\n\
        keyname\tLCtrl\tLCTRL\tLCONTROL\tLEFT_CTRL\tLEFTCTRL\n\
        keyname\tLShift\tLSHIFT\tLEFT_SHIFT\tLEFTSHIFT\n\
        keyname\tUp\tUP\tARROW_UP\n\
        keyname\tF5\n\
        keyname\tF9\n\
        keyname\tF10\n\
        keyname\tMouse1\tMOUSE1\tLMB\tLEFTMOUSE\n\
        keyname\tMouse2\tMOUSE2\tRMB\tRIGHTMOUSE\n\
        keyname\tMouse4\tMOUSE4\tXBUTTON1\n\
        reserved\tMouse1\n\
        reserved\tMouse2\n\
        reserved\tF9\n\
        reserved\tF10\n\
        fixed\tpause\tP\n\
        fixed\tmap\tnone\n\
        fixed\tdigit_dpad_up\t1\n\
        fixed\thotkey_on_foot\tF5\n\
        conflict\tjump\tsprint\tSpace\n\
        conflict\tradio\tpause\tP\n";

    fn sample() -> Catalog {
        parse(SAMPLE).expect("a catalogue")
    }

    #[test]
    fn a_full_catalogue_is_read_with_its_reserved_and_fixed_keys() {
        let cat = sample();
        assert_eq!(cat.file, "D:\\Clancy\\data\\7952987A\\controls.ini");
        assert_eq!(cat.current_profile, "custom");
        assert_eq!(cat.profiles.len(), 3);
        assert_eq!((cat.profiles[0].id.as_str(), cat.profiles[0].name.as_str()), ("classic", "Classic PC"));
        assert_eq!(cat.profile_name("modern"), "Modern PC");
        assert_eq!(cat.profile_name("odd"), "odd");
        assert_eq!(cat.sections.len(), 2);
        assert_eq!(cat.bindings.len(), 5);
        let crouch = cat.binding("crouch").expect("crouch");
        assert_eq!((crouch.section.as_str(), crouch.name.as_str(), crouch.help.as_str()), ("on_foot", "Crouch", "Crouch or take cover."));
        assert_eq!(crouch.builtin, ["LCtrl"]);
        assert_eq!(cat.presets.len(), 4);
        assert_eq!(cat.presets[3], ("modern".to_owned(), "crouch".to_owned(), vec!["C".to_owned()]));
        assert_eq!(cat.keys_of("crouch"), ["C", "LCtrl"]);
        // `none` is no key, and an action the catalogue has no `current` line for has none.
        assert!(cat.keys_of("sprint").is_empty());
        assert!(cat.keys_of("nothing").is_empty());
        // The other names of a key: a field each.
        assert_eq!(cat.keynames[3], KeyName { name: "Space".into(), aliases: vec!["SPACE".into(), "SPACEBAR".into()] });
        assert!(cat.keynames[0].aliases.is_empty());
        // The keys no action may take, and those bound outside the actions.
        assert_eq!(cat.reserved, ["Mouse1", "Mouse2", "F9", "F10"]);
        assert_eq!(cat.fixed.len(), 4);
        assert_eq!(cat.fixed[0], Fixed { id: "pause".into(), keys: vec!["P".into()] });
        assert!(cat.fixed[1].keys.is_empty(), "map: none");
        assert!(cat.is_fixed("pause") && cat.is_fixed("hotkey_on_foot") && !cat.is_fixed("jump"));
    }

    #[test]
    fn a_conflict_is_told_on_both_actions_and_one_with_a_fixed_key_on_the_action() {
        let cat = sample();
        assert_eq!(cat.conflicts.len(), 2);
        assert_eq!(cat.conflicts_of("jump"), [("sprint", "Space")]);
        assert_eq!(cat.conflicts_of("sprint"), [("jump", "Space")]);
        // With the pause key (fixed): on the action, and the other is no action.
        assert_eq!(cat.conflicts_of("radio"), [("pause", "P")]);
        assert!(cat.is_fixed(cat.conflicts_of("radio")[0].0) && cat.binding("pause").is_none());
        assert!(cat.conflicts_of("horn").is_empty());
        assert!(cat.conflicts_of("pause").iter().all(|(other, _)| *other == "radio"));
        // Every fixed id the runtime lists has words of the launcher's.
        for id in ["pause", "map", "confirm", "cancel", "melee", "digit_dpad_up", "digit_dpad_right", "hotkey_on_foot", "hotkey_mouse_capture", "hotkey_auto_center", "hotkey_sensitivity_down", "hotkey_sensitivity_up"] {
            let key = fixed_text_key(id).unwrap_or_else(|| panic!("{id}"));
            for lang in Lang::ALL {
                assert!(find(lang, key).is_some_and(|t| !t.trim().is_empty()), "{}: {key}", lang.code());
            }
        }
        assert_eq!(fixed_text_key("something_new"), None);
    }

    #[test]
    fn another_format_or_nothing_is_no_catalogue() {
        assert_eq!(parse(&SAMPLE.replace("controls\t1", "controls\t2")), None);
        assert_eq!(parse("error: unrecognized subcommand 'controls-catalog'\n"), None);
        assert_eq!(parse(""), None);
        // The header alone: no action to show.
        assert_eq!(parse("controls\t1\ncurrent_profile\tclassic\n"), None);
        // An action listed twice is one.
        let twice = format!("{SAMPLE}binding\tjump\ton_foot\tJump again\t\tSpace\t\n");
        assert_eq!(parse(&twice).expect("read").binding("jump").map(|b| b.name.as_str()), Some("Jump"));
        // Windows' line ends.
        assert_eq!(parse(&SAMPLE.replace('\n', "\r\n")), Some(sample()));
    }

    #[test]
    fn keys_are_a_comma_list_and_none_is_no_key() {
        assert_eq!(split_keys("W, Up"), ["W", "Up"]);
        assert_eq!(split_keys("none"), Vec::<String>::new());
        assert_eq!(split_keys("NONE"), Vec::<String>::new());
        assert_eq!(split_keys(""), Vec::<String>::new());
        assert_eq!(join_keys(&[]), "none");
        assert_eq!(join_keys(&["W".to_owned(), "Up".to_owned()]), "W,Up");
    }

    #[test]
    fn the_actions_are_grouped_by_section_and_one_not_listed_comes_last() {
        let cat = sample();
        let groups = cat.groups();
        let names: Vec<(&str, Vec<&str>)> = groups.iter().map(|(t, l)| (*t, l.iter().map(|b| b.key.as_str()).collect())).collect();
        assert_eq!(names, vec![("On foot", vec!["jump", "crouch", "sprint"]), ("Vehicles", vec!["horn"]), ("", vec!["radio"])]);
    }

    #[test]
    fn a_reset_gives_the_keys_of_the_layout_in_use_and_classics_under_custom() {
        let mut cat = sample();
        // Custom: Classic's keys.
        assert_eq!(cat.reset_profile(), "classic");
        assert_eq!(cat.reset_keys("crouch"), ["LCtrl"]);
        assert!(cat.is_default("jump"));
        assert!(!cat.is_default("crouch"));
        // No preset for the action: its built-in keys (sprint's LShift; it has none now).
        assert_eq!(cat.reset_keys("sprint"), ["LShift"]);
        assert!(!cat.is_default("sprint"));
        // Modern: its own, in any case and order.
        cat.current_profile = "modern".to_owned();
        assert_eq!(cat.reset_keys("crouch"), ["C"]);
        cat.current.retain(|(k, _)| k != "crouch");
        cat.current.push(("crouch".to_owned(), split_keys("c")));
        assert!(cat.is_default("crouch"));
    }

    #[test]
    fn a_key_pressed_is_named_as_the_catalogue_names_it_and_a_reserved_one_is_refused() {
        use egui::{Event, Key, Modifiers, PointerButton};
        let cat = sample();
        let key = |key| vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }];
        let click = |button| vec![Event::PointerButton { pos: egui::pos2(5.0, 5.0), button, pressed: true, modifiers: Modifiers::NONE }];
        // A frame's events with nothing pending before them.
        let capture = |cat: &Catalog, events: &[Event]| super::capture(cat, events, &mut None);
        assert_eq!(capture(&cat, &key(Key::C)), Capture::Key("C".into()));
        assert_eq!(capture(&cat, &key(Key::Num0)), Capture::Key("0".into()));
        assert_eq!(capture(&cat, &key(Key::F5)), Capture::Key("F5".into()));
        // The game's name, by one of its others.
        assert_eq!(capture(&cat, &key(Key::Space)), Capture::Key("Space".into()));
        assert_eq!(capture(&cat, &key(Key::ArrowUp)), Capture::Key("Up".into()));
        assert_eq!(capture(&cat, &click(PointerButton::Extra1)), Capture::Key("Mouse4".into()));
        // The keys no action may take are refused, by the catalogue's name.
        assert_eq!(capture(&cat, &key(Key::F9)), Capture::Reserved("F9".into()));
        assert_eq!(capture(&cat, &key(Key::F10)), Capture::Reserved("F10".into()));
        assert_eq!(capture(&cat, &click(PointerButton::Secondary)), Capture::Reserved("Mouse2".into()));
        // Esc gives up; the left button is the window's; a key with no name in the game is said.
        assert_eq!(capture(&cat, &key(Key::Escape)), Capture::Cancel);
        assert_eq!(capture(&cat, &click(PointerButton::Primary)), Capture::Nothing);
        assert_eq!(capture(&cat, &key(Key::Z)), Capture::Unknown);
        assert_eq!(capture(&cat, &key(Key::BrowserBack)), Capture::Unknown);
        // A release, a repeat and a move are no press; the first press is the one taken.
        let quiet = vec![
            Event::PointerMoved(egui::pos2(1.0, 1.0)),
            Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE },
            Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: true, modifiers: Modifiers::NONE },
        ];
        assert_eq!(capture(&cat, &quiet), Capture::Nothing);
        let mut two = quiet.clone();
        two.extend(key(Key::C));
        two.extend(key(Key::A));
        assert_eq!(capture(&cat, &two), Capture::Key("C".into()));
        // No names in the catalogue: nothing can be named.
        let bare = Catalog { keynames: Vec::new(), ..cat.clone() };
        assert_eq!(capture(&bare, &key(Key::A)), Capture::Unknown);
        assert_eq!(key_names(Key::Num7), ["7"]);
        assert_eq!(key_names(Key::F12), ["F12"]);
        assert!(key_names(Key::SuperLeft).is_empty() && key_names(Key::F25).is_empty());
    }

    /// Ctrl, Alt, Shift and the Windows keys are taken as they are let go, and only where nothing
    /// was pressed in between: Alt+Tab is neither Alt nor Tab, and Shift+A is no A.
    #[test]
    fn a_modifier_is_taken_at_its_release_and_never_from_a_combination() {
        use egui::{Event, Key, Modifiers};
        let cat = sample();
        let ev = |key, pressed, modifiers| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        let mut pending = None;
        // Ctrl down: nothing yet (it may start a combination); up, in a later frame: Ctrl.
        assert_eq!(capture(&cat, &[ev(Key::ControlLeft, true, Modifiers::CTRL)], &mut pending), Capture::Nothing);
        assert_eq!(pending, Some(Key::ControlLeft));
        assert_eq!(capture(&cat, &[ev(Key::ControlLeft, false, Modifiers::NONE)], &mut pending), Capture::Key("LCtrl".into()));
        assert_eq!(pending, None);
        // In one frame too.
        assert_eq!(capture(&cat, &[ev(Key::ShiftLeft, true, Modifiers::SHIFT), ev(Key::ShiftLeft, false, Modifiers::NONE)], &mut pending), Capture::Key("LShift".into()));
        // Alt+Tab: not Alt (its release finds nothing pending) and not Tab.
        let alt = Modifiers::ALT;
        assert_eq!(capture(&cat, &[ev(Key::AltLeft, true, alt)], &mut pending), Capture::Nothing);
        assert_eq!(capture(&cat, &[ev(Key::Tab, true, alt), ev(Key::Tab, false, alt)], &mut pending), Capture::Nothing);
        assert_eq!(capture(&cat, &[ev(Key::AltLeft, false, Modifiers::NONE)], &mut pending), Capture::Nothing);
        assert_eq!(pending, None);
        // Shift+A: no A, no Shift; two modifiers at once: neither.
        let shift_a = [ev(Key::ShiftLeft, true, Modifiers::SHIFT), ev(Key::A, true, Modifiers::SHIFT), ev(Key::A, false, Modifiers::SHIFT), ev(Key::ShiftLeft, false, Modifiers::NONE)];
        assert_eq!(capture(&cat, &shift_a, &mut pending), Capture::Nothing);
        let both = [ev(Key::ControlLeft, true, Modifiers::CTRL), ev(Key::ShiftLeft, true, Modifiers::CTRL), ev(Key::ShiftLeft, false, Modifiers::CTRL), ev(Key::ControlLeft, false, Modifiers::NONE)];
        assert_eq!(capture(&cat, &both, &mut pending), Capture::Nothing);
        // A modifier down, then Esc: given up, nothing left pending.
        assert_eq!(capture(&cat, &[ev(Key::AltLeft, true, alt), ev(Key::Escape, true, alt)], &mut pending), Capture::Cancel);
        assert_eq!(pending, None);
    }

    /// Only ids and key names of the runtime's shape reach a command line; the data folder goes as
    /// the path it is.
    #[test]
    fn what_is_not_an_id_or_a_key_name_is_never_written() {
        let data = Path::new("D:\\Clancy\\data");
        let keys = |action: &str, key: &str| Edit::Keys(vec![(action.to_owned(), vec![key.to_owned()])]);
        assert!(keys("jump", "Mouse4").valid() && keys("move_up", "0x1F").valid() && keys("jump", "LShift").valid());
        for bad in [keys("jump", "A B"), keys("jump", "A,B"), keys("jump", "x=y"), keys("Jump", "A"), keys("ju mp", "A"), keys("jump", ""), keys("", "A"), Edit::Keys(Vec::new())] {
            assert!(!bad.valid() && bad.args("en", data).is_none(), "{bad:?}");
        }
        assert!(Edit::Profile("classic".into()).valid() && Edit::Reset(ALL.into()).valid());
        for bad in [Edit::Profile("--file".into()), Edit::Profile("Classic".into()), Edit::Reset("all; x".into()), Edit::Reset(String::new())] {
            assert!(!bad.valid(), "{bad:?}");
        }
        // No key at all is `none`, which is valid.
        assert!(Edit::Keys(vec![("horn".into(), Vec::new())]).valid());
        let odd = Path::new("D:\\Saves, data=1\\x y");
        let args = catalog_args("en", odd);
        assert_eq!(args[4].as_os_str(), odd.as_os_str());
        assert_eq!(args.len(), 5);
    }

    #[test]
    fn a_byte_order_mark_and_spaces_around_an_action_are_taken_off() {
        let text = format!("\u{feff}{}current\t jump \tC\n", SAMPLE.replace("current\tjump\tSpace\n", ""));
        let cat = parse(&text).expect("a catalogue");
        assert_eq!(cat.keys_of("jump"), ["C"]);
        assert_eq!(cat.current.iter().filter(|(k, _)| k == "jump").count(), 1);
        // A catalogue stops at its most lines.
        let long = format!("{SAMPLE}{}", "keyname\tX\n".repeat(MAX_LINES));
        assert!(parse(&long).expect("read").keynames.len() < MAX_LINES);
    }

    #[test]
    fn a_mouse_button_has_a_cap_of_its_own() {
        assert_eq!(cap("Mouse1"), "Mouse 1");
        assert_eq!(cap("MOUSE5"), "Mouse 5");
        assert_eq!(cap("MouseWheel"), "MouseWheel");
        assert_eq!(cap("LShift"), "LShift");
    }

    #[test]
    fn a_switch_of_layout_replaces_every_key_but_to_custom() {
        let mut cat = sample();
        // In Custom: to Classic or Modern replaces all (asked first), to Custom is nothing.
        assert_eq!(switch(&cat, "classic"), Switch::Replaces);
        assert_eq!(switch(&cat, "modern"), Switch::Replaces);
        assert_eq!(switch(&cat, CUSTOM), Switch::Same);
        // In Classic: Custom keeps the keys, Classic is the one in use, Modern replaces.
        cat.current_profile = "classic".to_owned();
        assert_eq!(switch(&cat, CUSTOM), Switch::Keeps);
        assert_eq!(switch(&cat, "classic"), Switch::Same);
        assert_eq!(switch(&cat, "modern"), Switch::Replaces);
    }

    #[test]
    fn the_command_lines_have_the_language_and_the_data_folder() {
        let data = Path::new("D:\\Clancy\\data");
        let keys = vec![("jump".to_owned(), vec!["F".to_owned()]), ("horn".to_owned(), Vec::new()), ("crouch".to_owned(), vec!["C".to_owned(), "LCtrl".to_owned()])];
        let text = |args: Vec<OsString>| args.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<String>>();
        let edit = |e: Edit, code: &str| text(e.args(code, data).expect("valid"));
        assert_eq!(text(set_args("en", data, &keys, None)), ["--lang", "en", "controls-set", "--data", "D:\\Clancy\\data", "jump=F", "horn=none", "crouch=C,LCtrl"]);
        assert_eq!(text(set_args("pt", data, &[], Some("classic"))), ["--lang", "pt-BR", "controls-set", "--data", "D:\\Clancy\\data", "profile=classic"]);
        assert_eq!(text(reset_args("zh-TW", data, "jump")), ["--lang", "zh-TW", "controls-reset", "--data", "D:\\Clancy\\data", "jump"]);
        assert_eq!(text(reset_args("de", data, ALL)), ["--lang", "de", "controls-reset", "--data", "D:\\Clancy\\data", "all"]);
        assert_eq!(text(catalog_args("pt", data)), ["--lang", "pt-BR", "controls-catalog", "--data", "D:\\Clancy\\data"]);
        assert_eq!(edit(Edit::Keys(keys[..1].to_vec()), "en"), ["--lang", "en", "controls-set", "--data", "D:\\Clancy\\data", "jump=F"]);
        assert_eq!(edit(Edit::Profile("modern".to_owned()), "zh-CN"), ["--lang", "zh-CN", "controls-set", "--data", "D:\\Clancy\\data", "profile=modern"]);
        assert_eq!(edit(Edit::Reset("all".to_owned()), "pt"), ["--lang", "pt-BR", "controls-reset", "--data", "D:\\Clancy\\data", "all"]);
        // Every language of the launcher is a tag the runtime takes.
        for lang in Lang::ALL {
            let tag = crate::options::clancy_language(lang.code());
            assert!(["en", "de", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"].contains(&tag), "{tag}");
        }
    }

    #[test]
    fn the_errors_come_with_their_codes() {
        let text = "D3D12 runtime: asking Windows for SDK version 616\r\nerror\tjump\tunknown_key\tunknown key name: NOPE\r\nerror\t-\treadonly\tD:\\c.ini is read-only: nothing was written\nerror\tprofile\tunknown_profile\tunknown profile: x\nerror\n";
        assert_eq!(
            errors_in(text),
            [
                ControlError { action: "jump".into(), code: "unknown_key".into(), reason: "unknown key name: NOPE".into() },
                ControlError { action: String::new(), code: "readonly".into(), reason: "D:\\c.ini is read-only: nothing was written".into() },
                ControlError { action: "profile".into(), code: "unknown_profile".into(), reason: "unknown profile: x".into() },
            ]
        );
        assert!(errors_in("controls\t1\nfile\tD:\\c.ini\n").is_empty());
    }

    #[test]
    fn a_write_ends_by_the_programs_exit_says_the_layout_and_why_it_failed() {
        assert_eq!(outcome(true, "file\tD:\\c.ini\r\ncurrent_profile\tcustom\r\n", ""), Outcome::Done("custom".into()));
        assert_eq!(outcome(true, "", ""), Outcome::Done(String::new()));
        let failed = outcome(false, "error\tjump\treserved\treserved key: F10 (no action may take it)\n", "");
        assert_eq!(failed, Outcome::Failed(vec![ControlError { action: "jump".into(), code: "reserved".into(), reason: "reserved key: F10 (no action may take it)".into() }]));
        // The lines may come on either stream.
        assert!(matches!(outcome(false, "", "error\thorn\tno_key\tno key given\n"), Outcome::Failed(e) if e.len() == 1 && e[0].code == "no_key"));
        // None of the agreed shape (an older clancy.exe): the first words it gave, with no code.
        assert_eq!(
            outcome(false, "D3D12 runtime: asking Windows for SDK version 616\n", "\nerror: unrecognized subcommand 'controls-set'\nmore\n"),
            Outcome::Failed(vec![ControlError { action: String::new(), code: String::new(), reason: "error: unrecognized subcommand 'controls-set'".into() }])
        );
    }

    #[test]
    fn the_errors_are_told_in_the_launchers_words_by_their_code() {
        let cat = sample();
        let errors = vec![
            ControlError { action: "jump".into(), code: "reserved".into(), reason: "reserved key: F10".into() },
            ControlError { action: String::new(), code: "readonly".into(), reason: "read-only".into() },
            ControlError { action: "other".into(), code: "something_new".into(), reason: "a new reason".into() },
            ControlError { action: String::new(), code: String::new(), reason: String::new() },
        ];
        let pt = |code: &str| text_key(code).map(|k| crate::texts::text(Lang::Pt, &k));
        let told = describe(&errors, Some(&cat), &pt);
        let lines: Vec<&str> = told.lines().collect();
        assert_eq!(lines.len(), 3, "{told}");
        assert_eq!(lines[0], format!("Jump: {}", crate::texts::text(Lang::Pt, "ck_err_reserved")));
        assert_eq!(lines[1], crate::texts::text(Lang::Pt, "ck_err_readonly"));
        // A code this launcher does not know: its English reason, as a last resort; an action the
        // catalogue does not list (or `profile`) is not named by its raw id.
        assert_eq!(lines[2], "a new reason");
        assert!(!told.contains("reserved key") && !told.contains("read-only"));
        assert_eq!(describe(&[], None, &pt), "");
        let profile = [ControlError { action: "profile".into(), code: "unknown_profile".into(), reason: "unknown profile: x".into() }];
        assert_eq!(describe(&profile, Some(&cat), &pt), crate::texts::text(Lang::Pt, "ck_err_unknown_profile"));
        // A command that did not end in time: the launcher's own words.
        let late = [ControlError { action: String::new(), code: TIMEOUT.into(), reason: TIMEOUT.into() }];
        assert_eq!(describe(&late, None, &pt), crate::texts::text(Lang::Pt, "ck_timeout"));
        assert_eq!(text_key(TIMEOUT).as_deref(), Some("ck_timeout"));
        // Every code has its words, in every language (not English's but in English).
        for code in codes::ALL {
            let key = text_key(code).expect("a known code");
            let english = find(Lang::En, &key).unwrap_or_else(|| panic!("en: {key}"));
            for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
                let t = find(lang, &key).unwrap_or_default();
                assert!(!t.trim().is_empty() && t != english, "{}: {key}", lang.code());
            }
        }
        assert_eq!(text_key("nope"), None);
    }
}
