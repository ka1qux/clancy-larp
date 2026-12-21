//! The keys of the layer's mouse & keyboard (`controls.ini`) for the launcher:
//! `clancy controls-catalog`, `clancy controls-set` and `clancy controls-reset`.
//! They read and write the file with the functions F10 → Controls edits it
//! with, so that both always agree.
//!
//! The catalogue is one line a record, its fields apart by tabs (shown as `→`;
//! a tab or a line break in a text is made a space):
//!
//! ```text
//! controls → 1
//! file → <the controls.ini the game reads>
//! current_profile → <id>
//! profile → <id> → <name> → <default 0|1>
//! section → <id> → <title>
//! binding → <key> → <section> → <name> → <help> → <built-in keys> → <aliases, apart by commas>
//! preset → <profile> → <key> → <keys>
//! current → <key> → <keys>
//! keyname → <name> → <other name>…
//! reserved → <key name>
//! fixed → <id> → <keys>
//! conflict → <key> → <other key or fixed id> → <key name>
//! ```
//!
//! `<keys>` are key names apart by `, ` (`none`: unbound). `preset` gives, for
//! Classic PC and Modern PC, the keys each action has under that profile;
//! `current` what it has now, with the file as the game reads it. `keyname`
//! lists the names a key text may use (case does not matter; `0x<hex>`, a
//! virtual key's number, is taken too), the first the one the file is written
//! with. `reserved` names the keys no action may take ([`RESERVED`]). `fixed`
//! gives the keys bound outside the actions listed: the file's own lines
//! (`pause`, `map`, `confirm`, `cancel`, `melee`) and the layer's fixed keys
//! (1 to 4 on the D-pad, F5, F6, F8, `[` and `]`). `conflict` names an action
//! and another action or fixed id with the same key where both act at once (the
//! vehicle's and the pilot seat's keys take their key over from the others
//! there, so only clash among themselves and with the layer's own keys).
//!
//! `controls-set` and `controls-reset` fail with one [`Failure`] per thing
//! wrong, each with a fixed code ([`codes`]) the launcher can go by.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{
    CONTROLS, ControlMeta, KEY_NAMES, Profile, apply_profile_to, bind_in, bound_keys_in, clean_binding,
    configured_keys, decode_controls, keys_text, normalize_rebind_vk, parse_ini_text, parse_vk, reset_all_in, reset_in,
    save_atomic, settle_loaded, vk_name,
};

/// The version of the catalogue's format, its first line's.
pub const VERSION: u32 = 1;

/// The catalogue's sections, in order, with their actions (every one of [`CONTROLS`] once).
const SECTIONS: &[(&str, &[&str])] = &[
    (
        "on_foot",
        &[
            "move_up",
            "move_down",
            "move_left",
            "move_right",
            "walk",
            "sprint",
            "jump",
            "reload",
            "enter_vehicle",
            "interact",
            "weapon_wheel",
            "cover",
            "crouch",
            "look_behind",
            "focus",
            "shoot_key",
            "aim_key",
        ],
    ),
    ("vehicle", &["handbrake", "horn", "radio_wheel", "headlights"]),
    (
        "aircraft",
        &[
            "flight_throttle_up",
            "flight_throttle_down",
            "flight_yaw_left",
            "flight_yaw_right",
            "flight_pitch_down",
            "flight_pitch_up",
            "flight_roll_left",
            "flight_roll_right",
            "flight_fire",
            "flight_gear",
        ],
    ),
    ("menus", &["menu", "view", "dpad_up", "dpad_down", "dpad_left", "dpad_right"]),
    (
        "camera",
        &[
            "right_stick_mouse",
            "right_stick_up",
            "right_stick_down",
            "right_stick_left",
            "right_stick_right",
            "left_stick_drag",
            "right_stick_drag",
        ],
    ),
];

/// Keys no action may take, as F10's capture refuses them: Mouse1 and Mouse2
/// (always the triggers), F9 (the performance panel's: the title never sees
/// it) and F10 (the menu's).
pub const RESERVED: &[u8] = &[0x01, 0x02, 0x78, 0x79];

/// The codes of [`Failure`], fixed for the launcher.
pub mod codes {
    /// An argument that is not `<action>=<keys>` or `profile=<id>`, or none.
    pub const BAD_ARGUMENT: &str = "bad_argument";
    /// No action has that name.
    pub const UNKNOWN_ACTION: &str = "unknown_action";
    /// A key name not known ([`super::KEY_NAMES`]), or an empty one in a list.
    pub const UNKNOWN_KEY: &str = "unknown_key";
    /// No key given (`none` unbinds).
    pub const NO_KEY: &str = "no_key";
    /// A key no action may take ([`super::RESERVED`]).
    pub const RESERVED: &str = "reserved";
    /// A profile other than classic, modern or custom.
    pub const UNKNOWN_PROFILE: &str = "unknown_profile";
    /// The file is there but cannot be read.
    pub const READ: &str = "read";
    /// The file is read-only.
    pub const READONLY: &str = "readonly";
    /// The file cannot be written.
    pub const WRITE: &str = "write";
    /// The data folder could not be found (the command line's, not this module's).
    pub const CONFIG: &str = "config";
}

/// Where an action's keys act, for [`conflicts`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    /// Everywhere.
    Always,
    /// On foot only (`walk`), beside the ones that act everywhere.
    OnFoot,
    /// At the wheel, in place of the key's other action there.
    Vehicle,
    /// In the pilot's seat, in place of the key's other action there.
    Aircraft,
}

fn section_of(key: &str) -> &'static str {
    SECTIONS.iter().find(|(_, keys)| keys.contains(&key)).map_or("on_foot", |(id, _)| id)
}

fn context_of(key: &str) -> Context {
    match section_of(key) {
        _ if key == "walk" => Context::OnFoot,
        "vehicle" => Context::Vehicle,
        "aircraft" => Context::Aircraft,
        _ => Context::Always,
    }
}

fn act_together(a: Context, b: Context) -> bool {
    a == b || matches!((a, b), (Context::Always, Context::OnFoot) | (Context::OnFoot, Context::Always))
}

fn clean(text: &str) -> String {
    text.replace(['\t', '\r', '\n'], " ")
}

fn localized(key: String, english: &'static str) -> &'static str {
    clancy_core::i18n::lookup(&key).unwrap_or(english)
}

fn label(meta: &ControlMeta) -> &'static str {
    localized(format!("controls.bind.{}.label", meta.key), meta.label)
}

fn about(meta: &ControlMeta) -> &'static str {
    localized(format!("controls.bind.{}.about", meta.key), meta.about)
}

/// The profile's name in the display language.
fn profile_name(p: Profile) -> &'static str {
    let english = match p {
        Profile::Classic => "Classic PC",
        Profile::Modern => "Modern PC",
        Profile::Custom => "Custom",
    };
    localized(format!("controls.profile.{}", p.as_str()), english)
}

/// Keys as the catalogue gives them: their names, or `none`.
fn shown(keys: &[u8]) -> String {
    if keys.is_empty() { "none".to_owned() } else { keys_text(keys) }
}

/// The action's keys built in (with no line of its own in the file).
fn built_in(meta: &ControlMeta) -> String {
    shown(&meta.default_text.split(',').filter_map(|part| parse_vk(part.trim())).collect::<Vec<_>>())
}

/// The action's keys under profile `p` (its preset's where it names the action, else built in).
fn preset_keys(p: Profile, meta: &ControlMeta) -> String {
    p.preset()
        .iter()
        .find(|(k, _)| *k == meta.key)
        .and_then(|&(_, v)| clean_binding(v))
        .unwrap_or_else(|| built_in(meta))
}

/// A `controls.ini` as the game reads it: its text and entries once the load
/// settled them ([`settle_loaded`]), and its profile.
struct Opened {
    path: PathBuf,
    /// The file was there (a new one is made, without replacing one made meanwhile).
    existed: bool,
    before: String,
    raw: String,
    entries: HashMap<String, String>,
    profile: Profile,
}

fn open(path: &Path) -> Result<Opened, String> {
    let (existed, text) = match std::fs::read(path) {
        Ok(bytes) => (true, decode_controls(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, String::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let mut raw = text.clone();
    let mut entries = parse_ini_text(&raw);
    let env = std::env::var("CLANCY_KEYBOARD_DRIVING").ok();
    let settled = settle_loaded(&mut raw, &mut entries, env.as_deref());
    Ok(Opened { path: path.to_owned(), existed, before: text, raw, entries, profile: settled.profile })
}

/// The `controls.ini` the commands use: `file` when given, else the one the
/// game reads (the first of its places that can be read, `settings` the
/// title's settings file in the data folder), else where the game would write
/// one first.
pub fn resolve(file: Option<&Path>, settings: &Path) -> PathBuf {
    match file {
        Some(file) => file.to_owned(),
        None => super::find_controls(settings).0,
    }
}

/// A key bound outside the actions listed ([`fixed_keys`]).
struct Fixed {
    id: &'static str,
    keys: Vec<u8>,
    /// The layer's own key (its window's): it acts in a vehicle and the pilot's seat too.
    everywhere: bool,
}

/// The keys bound outside [`CONTROLS`]: the file's own lines as `build_bindings`
/// reads them (with their built-in keys), the digits on the D-pad, and the
/// keys the layer's window takes (F5 on-foot mode, F6 the mouse, F8 the vehicle
/// camera, `[` and `]` the mouse's speed).
fn fixed_keys(entries: &HashMap<String, String>) -> Vec<Fixed> {
    let file = |id: &'static str, default: &[u8]| Fixed {
        id,
        keys: configured_keys(entries, [id]).unwrap_or_else(|| default.to_vec()),
        everywhere: false,
    };
    let fixed = |id: &'static str, vk: u8, everywhere: bool| Fixed { id, keys: vec![vk], everywhere };
    vec![
        file("pause", b"P"),
        file("map", b"M"),
        file("confirm", &[0x0D]),
        file("cancel", &[0x08]),
        file("melee", &[]),
        fixed("digit_dpad_up", b'1', false),
        fixed("digit_dpad_down", b'2', false),
        fixed("digit_dpad_left", b'3', false),
        fixed("digit_dpad_right", b'4', false),
        fixed("hotkey_on_foot", 0x74, true),
        fixed("hotkey_mouse_capture", 0x75, true),
        fixed("hotkey_auto_center", 0x77, true),
        fixed("hotkey_sensitivity_down", 0xDB, true),
        fixed("hotkey_sensitivity_up", 0xDD, true),
    ]
}

/// Pairs of an action and another action or fixed key ([`fixed_keys`]) that share
/// a key where both act at once, with the key.
fn conflicts(entries: &HashMap<String, String>) -> Vec<(&'static str, &'static str, u8)> {
    let keys: Vec<(&ControlMeta, Vec<u8>)> = CONTROLS
        .iter()
        .map(|m| (m, bound_keys_in(entries, m).into_iter().map(normalize_rebind_vk).collect()))
        .collect();
    let mut out = Vec::new();
    for (i, (a, a_keys)) in keys.iter().enumerate() {
        for (b, b_keys) in &keys[i + 1..] {
            if !act_together(context_of(a.key), context_of(b.key)) {
                continue;
            }
            for &vk in a_keys {
                if b_keys.contains(&vk) && !out.contains(&(a.key, b.key, vk)) {
                    out.push((a.key, b.key, vk));
                }
            }
        }
    }
    let fixed = fixed_keys(entries);
    for (a, a_keys) in &keys {
        let general = matches!(context_of(a.key), Context::Always | Context::OnFoot);
        for f in fixed.iter().filter(|f| f.everywhere || general) {
            for &vk in a_keys {
                if f.keys.iter().any(|&k| normalize_rebind_vk(k) == vk) && !out.contains(&(a.key, f.id, vk)) {
                    out.push((a.key, f.id, vk));
                }
            }
        }
    }
    out
}

/// The catalogue of the file at `path`, in the language chosen (`clancy_core::i18n`),
/// or why the file cannot be read (a missing one is listed as the game starts one).
pub fn catalog(path: &Path) -> Result<String, Vec<Failure>> {
    let opened = open(path).map_err(|reason| vec![Failure::new("-", codes::READ, reason)])?;
    let t = clancy_core::i18n::text;
    let mut out = vec![
        format!("controls\t{VERSION}"),
        format!("file\t{}", clean(&opened.path.display().to_string())),
        format!("current_profile\t{}", opened.profile.as_str()),
    ];
    for p in Profile::ALL {
        out.push(format!("profile\t{}\t{}\t{}", p.as_str(), clean(profile_name(p)), u8::from(p == Profile::Classic)));
    }
    for (id, _) in SECTIONS {
        out.push(format!("section\t{id}\t{}", clean(t(&format!("controls.section.{id}")))));
    }
    for meta in CONTROLS {
        out.push(format!(
            "binding\t{}\t{}\t{}\t{}\t{}\t{}",
            meta.key,
            section_of(meta.key),
            clean(label(meta)),
            clean(about(meta)),
            built_in(meta),
            meta.aliases.join(","),
        ));
    }
    for p in [Profile::Classic, Profile::Modern] {
        for meta in CONTROLS {
            out.push(format!("preset\t{}\t{}\t{}", p.as_str(), meta.key, preset_keys(p, meta)));
        }
    }
    for meta in CONTROLS {
        out.push(format!("current\t{}\t{}", meta.key, shown(&bound_keys_in(&opened.entries, meta))));
    }
    for c in (b'A'..=b'Z').chain(b'0'..=b'9') {
        out.push(format!("keyname\t{}", c as char));
    }
    for &(vk, names) in KEY_NAMES {
        let first = vk_name(vk);
        let mut line = format!("keyname\t{first}");
        // A comma parts the keys of a line: it cannot name one.
        for name in names.iter().filter(|n| !n.eq_ignore_ascii_case(&first) && **n != ",") {
            line.push('\t');
            line.push_str(name);
        }
        out.push(line);
    }
    for &vk in RESERVED {
        out.push(format!("reserved\t{}", vk_name(vk)));
    }
    for f in fixed_keys(&opened.entries) {
        out.push(format!("fixed\t{}\t{}", f.id, shown(&f.keys)));
    }
    for (a, b, vk) in conflicts(&opened.entries) {
        out.push(format!("conflict\t{a}\t{b}\t{}", vk_name(vk)));
    }
    let mut text = out.join("\n");
    text.push('\n');
    Ok(text)
}

/// What a command could not do: the action (`-` when it is not one action's,
/// `profile`), a fixed code ([`codes`]) and why, in English.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub key: String,
    pub code: &'static str,
    pub reason: String,
}

impl Failure {
    pub fn new(key: &str, code: &'static str, reason: impl Into<String>) -> Failure {
        Failure { key: key.to_owned(), code, reason: reason.into() }
    }
}

/// A command that wrote its file: where, and the profile it has now.
#[derive(Debug)]
pub struct Done {
    pub path: PathBuf,
    pub profile: &'static str,
}

/// The action a name (its key or an alias, any case) means.
fn action(name: &str) -> Option<&'static ControlMeta> {
    let name = name.trim();
    CONTROLS
        .iter()
        .find(|m| m.key.eq_ignore_ascii_case(name) || m.aliases.iter().any(|a| a.eq_ignore_ascii_case(name)))
}

/// A key text checked and written as the file keeps it, or its code and why not.
fn key_text(value: &str) -> Result<String, (&'static str, String)> {
    if value.trim().is_empty() {
        return Err((codes::NO_KEY, "no key given (none unbinds)".to_owned()));
    }
    let text = clean_binding(value).ok_or_else(|| {
        let unknown: Vec<&str> =
            value.split(',').map(str::trim).filter(|part| parse_vk(part).is_none()).collect();
        let reason = match unknown.as_slice() {
            [] | [""] => "an empty key name in the list".to_owned(),
            names => format!("unknown key name: {}", names.join(", ")),
        };
        (codes::UNKNOWN_KEY, reason)
    })?;
    let reserved: Vec<String> = value
        .split(',')
        .filter_map(|part| parse_vk(part.trim()))
        .filter(|vk| RESERVED.contains(vk))
        .map(vk_name)
        .collect();
    if !reserved.is_empty() {
        return Err((codes::RESERVED, format!("reserved key: {} (no action may take it)", reserved.join(", "))));
    }
    Ok(text)
}

/// Writes the edited file, unless the edit changed nothing.
fn save(o: &Opened) -> Result<Done, Vec<Failure>> {
    let done = Done { path: o.path.clone(), profile: o.profile.as_str() };
    if o.existed && o.raw == o.before {
        return Ok(done);
    }
    if o.existed
        && let Ok(meta) = std::fs::metadata(&o.path)
        && meta.permissions().readonly()
    {
        let reason = format!("{} is read-only: nothing was written", o.path.display());
        return Err(vec![Failure::new("-", codes::READONLY, reason)]);
    }
    save_atomic(&o.path, &o.raw, o.existed).map_err(|e| {
        let reason = format!("cannot write {}: {e}; nothing was written", o.path.display());
        vec![Failure::new("-", codes::WRITE, reason)]
    })?;
    Ok(done)
}

/// `clancy controls-set`: each `<action>=<keys>` (`none` unbinds) and
/// `profile=<id>`, as F10 → Controls does them. A profile comes first: Classic
/// PC or Modern PC replaces every action's keys with its own, Custom only names
/// the profile. Each key set after it makes the profile Custom. Every argument
/// is checked before anything is written: with any wrong, nothing is.
pub fn set(path: &Path, args: &[String]) -> Result<Done, Vec<Failure>> {
    let mut failures = Vec::new();
    let mut profile = None;
    let mut binds: Vec<(&'static ControlMeta, String)> = Vec::new();
    if args.is_empty() {
        failures.push(Failure::new("-", codes::BAD_ARGUMENT, "nothing to set: give <action>=<keys> or profile=<id>"));
    }
    for arg in args {
        let Some((name, value)) = arg.split_once('=') else {
            failures.push(Failure::new(arg.trim(), codes::BAD_ARGUMENT, "expected <action>=<keys> or profile=<id>"));
            continue;
        };
        let name = name.trim();
        if name.eq_ignore_ascii_case("profile") {
            match Profile::parse(value) {
                Some(p) => profile = Some(p),
                None => failures.push(Failure::new(
                    "profile",
                    codes::UNKNOWN_PROFILE,
                    format!("unknown profile: {} (classic, modern or custom)", value.trim()),
                )),
            }
            continue;
        }
        let Some(meta) = action(name) else {
            failures.push(Failure::new(name, codes::UNKNOWN_ACTION, "unknown action"));
            continue;
        };
        match key_text(value) {
            Ok(text) => {
                binds.retain(|(m, _)| m.key != meta.key);
                binds.push((meta, text));
            }
            Err((code, reason)) => failures.push(Failure::new(meta.key, code, reason)),
        }
    }
    if !failures.is_empty() {
        return Err(failures);
    }
    let mut o = open(path).map_err(|reason| vec![Failure::new("-", codes::READ, reason)])?;
    if let Some(p) = profile {
        apply_profile_to(&mut o.raw, &mut o.entries, p);
        o.profile = p;
    }
    for (meta, text) in &binds {
        bind_in(&mut o.raw, &mut o.entries, meta, text);
        o.profile = Profile::Custom;
    }
    save(&o)
}

/// `clancy controls-reset`: one action (`all`: every one) back to the keys of the
/// current profile, Classic PC's under Custom ([`reset_in`], [`reset_all_in`]);
/// the profile stays.
pub fn reset(path: &Path, which: &str) -> Result<Done, Vec<Failure>> {
    let which = which.trim();
    let meta = if which.eq_ignore_ascii_case("all") {
        None
    } else {
        Some(action(which).ok_or_else(|| vec![Failure::new(which, codes::UNKNOWN_ACTION, "unknown action")])?)
    };
    let mut o = open(path).map_err(|reason| vec![Failure::new("-", codes::READ, reason)])?;
    match meta {
        Some(meta) => reset_in(&mut o.raw, &mut o.entries, meta, o.profile),
        None => reset_all_in(&mut o.raw, &mut o.entries, o.profile),
    }
    save(&o)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own under the system's temporary one.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clancy-controls-cmd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn lines(text: &str) -> Vec<Vec<&str>> {
        text.lines().map(|l| l.split('\t').collect()).collect()
    }

    /// The catalogue's `current` keys of `key` for the file at `path`.
    fn current(path: &Path, key: &str) -> String {
        let text = catalog(path).unwrap();
        lines(&text)
            .into_iter()
            .find(|l| l[0] == "current" && l[1] == key)
            .map(|l| l[2].to_owned())
            .unwrap()
    }

    fn reread(path: &Path) -> (String, Profile) {
        let o = open(path).unwrap();
        (std::fs::read_to_string(path).unwrap(), o.profile)
    }

    #[test]
    fn every_action_is_in_one_section() {
        let listed: Vec<&str> = SECTIONS.iter().flat_map(|(_, keys)| keys.iter().copied()).collect();
        assert_eq!(listed.len(), CONTROLS.len());
        for meta in CONTROLS {
            assert_eq!(listed.iter().filter(|k| **k == meta.key).count(), 1, "{}", meta.key);
        }
    }

    #[test]
    fn the_catalog_lists_every_control_as_controls_has_it() {
        let dir = scratch("catalog");
        let text = catalog(&dir.join("controls.ini")).unwrap();
        let lines = lines(&text);
        assert_eq!(lines[0], ["controls", "1"]);
        assert_eq!(lines[1][0], "file");
        assert_eq!(lines[2], ["current_profile", "classic"]);
        let profiles: Vec<_> = lines.iter().filter(|l| l[0] == "profile").collect();
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles.iter().filter(|l| l[3] == "1").count(), 1);
        let sections: Vec<&str> = lines.iter().filter(|l| l[0] == "section").map(|l| l[1]).collect();
        let bindings: Vec<_> = lines.iter().filter(|l| l[0] == "binding").collect();
        assert_eq!(bindings.len(), CONTROLS.len());
        for (l, meta) in bindings.iter().zip(CONTROLS) {
            assert_eq!(l.len(), 7, "{l:?}");
            assert_eq!(l[1], meta.key);
            assert!(sections.contains(&l[2]), "{l:?}");
            assert_eq!(l[3], meta.label);
            assert_eq!(l[4], meta.about);
            assert_eq!(l[5], if meta.default_text == "none" { "none" } else { meta.default_text }, "{l:?}");
            assert_eq!(l[6], meta.aliases.join(","));
        }
        for p in ["classic", "modern"] {
            let preset: Vec<&str> = lines.iter().filter(|l| l[0] == "preset" && l[1] == p).map(|l| l[2]).collect();
            assert_eq!(preset, CONTROLS.iter().map(|m| m.key).collect::<Vec<_>>(), "{p}");
        }
        // Both presets fly with the same pilot-seat keys.
        for meta in CONTROLS.iter().filter(|m| m.key.starts_with("flight_")) {
            let keys = |p: &str| lines.iter().find(|l| l[0] == "preset" && l[1] == p && l[2] == meta.key).unwrap()[3];
            assert_ne!(keys("modern"), "none", "{}", meta.key);
            assert_eq!(keys("modern"), keys("classic"), "{}", meta.key);
        }
        let current: Vec<&str> = lines.iter().filter(|l| l[0] == "current").map(|l| l[1]).collect();
        assert_eq!(current.len(), CONTROLS.len());
        // A new file is Classic PC's: the current keys are its preset's.
        for l in lines.iter().filter(|l| l[0] == "current") {
            let preset = lines.iter().find(|p| p[0] == "preset" && p[1] == "classic" && p[2] == l[1]).unwrap();
            assert_eq!(l[2], preset[3], "{l:?}");
        }
        // Every key name a key text can use, each once, the first as the file writes it.
        let names: Vec<&str> = lines.iter().filter(|l| l[0] == "keyname").flat_map(|l| l[1..].iter().copied()).collect();
        for (i, name) in names.iter().enumerate() {
            assert!(parse_vk(name).is_some(), "{name}");
            assert!(!names[..i].iter().any(|n| n.eq_ignore_ascii_case(name)), "{name} twice");
        }
        for l in lines.iter().filter(|l| l[0] == "keyname") {
            assert_eq!(vk_name(parse_vk(l[1]).unwrap()), l[1]);
        }
        for name in ["MOUSE1", "Mouse5", "Space", "NumAdd", "CapsLock"] {
            assert!(names.iter().any(|n| n.eq_ignore_ascii_case(name)), "{name}");
        }
        // The reserved keys, and the fixed ones as the file has them (Classic PC: no map key).
        let reserved: Vec<&str> = lines.iter().filter(|l| l[0] == "reserved").map(|l| l[1]).collect();
        assert_eq!(reserved, ["Mouse1", "Mouse2", "F9", "F10"]);
        assert!(lines.iter().any(|l| *l == ["fixed", "pause", "P"]), "{text}");
        assert!(lines.iter().any(|l| *l == ["fixed", "map", "none"]), "{text}");
        assert!(lines.iter().any(|l| *l == ["fixed", "digit_dpad_up", "1"]), "{text}");
        // Neither preset has keys that clash.
        assert!(!lines.iter().any(|l| l[0] == "conflict"), "{text}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_english_texts_are_the_menus() {
        // The tests run in English (no language chosen): its texts are the menu's own.
        for meta in CONTROLS {
            assert_eq!(clancy_core::i18n::lookup(&format!("controls.bind.{}.label", meta.key)), Some(meta.label));
            assert_eq!(clancy_core::i18n::lookup(&format!("controls.bind.{}.about", meta.key)), Some(meta.about));
        }
        for (id, _) in SECTIONS {
            assert!(clancy_core::i18n::lookup(&format!("controls.section.{id}")).is_some(), "{id}");
        }
        for p in Profile::ALL {
            assert!(clancy_core::i18n::lookup(&format!("controls.profile.{}", p.as_str())).is_some());
        }
    }

    #[test]
    fn modern_presets_have_no_conflicts_and_a_shared_key_is_one() {
        assert!(conflicts(&HashMap::new()).is_empty());
        assert!(conflicts(&super::super::preset_entries(Profile::Modern)).is_empty());
        let entries = parse_ini_text("jump = G\nwalk = G\nhorn = G\nflight_gear = G\ncover = LShift\nsprint = Shift\n");
        let found = conflicts(&entries);
        assert!(found.contains(&("jump", "walk", b'G')), "{found:?}");
        assert!(found.contains(&("sprint", "cover", 0x10)), "{found:?}");
        // The vehicle's and the pilot seat's keys take theirs over there.
        assert!(!found.iter().any(|(a, b, _)| [*a, *b].contains(&"horn") || [*a, *b].contains(&"flight_gear")), "{found:?}");
    }

    #[test]
    fn the_fixed_keys_clash_too() {
        let entries = parse_ini_text(
            "jump = P\nreload = 2\ncover = Enter\nhorn = F5\nheadlights = P\nmelee = K\nflight_fire = K\nfocus = K\nview = M\n",
        );
        let found = conflicts(&entries);
        for want in [
            ("jump", "pause", b'P'),
            ("reload", "digit_dpad_down", b'2'),
            ("cover", "confirm", 0x0D),
            ("horn", "hotkey_on_foot", 0x74),
            ("focus", "melee", b'K'),
            ("view", "map", b'M'),
        ] {
            assert!(found.contains(&want), "{want:?} not in {found:?}");
        }
        // The vehicle's and the pilot seat's keys take the game's own over there; the layer's stay.
        assert!(!found.iter().any(|(a, _, _)| ["headlights", "flight_fire"].contains(a)), "{found:?}");
        // With map unbound in the file, M is free.
        assert!(!conflicts(&parse_ini_text("map = none\nview = M\n")).iter().any(|(_, b, _)| *b == "map"));
    }

    #[test]
    fn reserved_keys_are_refused_with_their_code() {
        let dir = scratch("reserved");
        let path = dir.join("controls.ini");
        let err = set(&path, &args(&["jump=F10", "cover=Q, lmb", "focus=Mouse2", "walk=F9", "sprint=Mouse3"])).unwrap_err();
        let got: Vec<(&str, &str)> = err.iter().map(|f| (f.key.as_str(), f.code)).collect();
        assert_eq!(got, [("jump", "reserved"), ("cover", "reserved"), ("focus", "reserved"), ("walk", "reserved")], "{err:?}");
        assert!(err[1].reason.contains("Mouse1"), "{err:?}");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error() {
        let dir = scratch("unreadable");
        // A folder where the file should be: there, but no file to read.
        let path = dir.join("controls.ini");
        std::fs::create_dir_all(&path).unwrap();
        for err in [catalog(&path).unwrap_err(), set(&path, &args(&["jump=E"])).unwrap_err(), reset(&path, "all").unwrap_err()] {
            assert_eq!(err.len(), 1);
            assert_eq!((err[0].key.as_str(), err[0].code), ("-", "read"), "{err:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_edit_under_classic_turns_custom_and_keeps_the_rest() {
        let dir = scratch("classic-edit");
        let path = dir.join("controls.ini");
        let done = set(&path, &args(&["profile=classic"])).unwrap();
        assert_eq!(done.profile, "classic");
        assert_eq!(reread(&path).1, Profile::Classic);
        let done = set(&path, &args(&["jump=Mouse4"])).unwrap();
        assert_eq!(done.profile, "custom");
        let (text, profile) = reread(&path);
        assert_eq!(profile, Profile::Custom);
        assert!(text.contains("jump = Mouse4"), "{text}");
        assert!(text.contains("profile = custom"), "{text}");
        // The other keys are the preset's still.
        assert_eq!(current(&path, "cover"), "Q, Mouse3");
        assert_eq!(current(&path, "jump"), "Mouse4");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_edit_takes_the_aliases_out() {
        let dir = scratch("aliases");
        let path = dir.join("controls.ini");
        std::fs::write(&path, "profile = custom\nx = Mouse3\nA = Enter\nsprint = Shift\nback = Tab\n").unwrap();
        set(&path, &args(&["jump=E", "sprint=none", "Select=V"])).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let keys: Vec<String> = parse_ini_text(&text).into_keys().collect();
        for gone in ["x", "a", "back", "select"] {
            assert!(!keys.iter().any(|k| k == gone), "{gone} still in {text}");
        }
        assert!(text.contains("jump = E") && text.contains("sprint = none") && text.contains("view = V"), "{text}");
        assert_eq!(current(&path, "sprint"), "none");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_profile_replaces_or_keeps_the_keys() {
        let dir = scratch("profile");
        let path = dir.join("controls.ini");
        std::fs::write(&path, "sensitivity = 2.50\nprofile = custom\njump = G\ncover = H\n").unwrap();
        // Custom only names the profile.
        set(&path, &args(&["profile=custom"])).unwrap();
        assert_eq!(current(&path, "jump"), "G");
        assert_eq!(current(&path, "cover"), "H");
        // Modern PC takes every key line out: the built-in keys.
        set(&path, &args(&["profile=modern"])).unwrap();
        let (text, profile) = reread(&path);
        assert_eq!(profile, Profile::Modern);
        assert!(text.contains("sensitivity = 2.50"), "{text}");
        assert_eq!(current(&path, "jump"), "Space");
        assert_eq!(current(&path, "cover"), "Q");
        // Classic PC writes its preset; a key in the same call comes after and makes it Custom.
        let done = set(&path, &args(&["profile=classic", "cover=Z"])).unwrap();
        assert_eq!(done.profile, "custom");
        assert_eq!(current(&path, "jump"), "B");
        assert_eq!(current(&path, "cover"), "Z");
        assert_eq!(reread(&path).1, Profile::Custom);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_wrong_argument_writes_nothing() {
        let dir = scratch("invalid");
        let path = dir.join("controls.ini");
        let before = "# mine\nprofile = custom\njump = G\n";
        std::fs::write(&path, before).unwrap();
        let err = set(&path, &args(&["jump=E", "cover=Banana", "fly=Q", "profile=retro", "walk="])).unwrap_err();
        let keys: Vec<(&str, &str)> = err.iter().map(|f| (f.key.as_str(), f.code)).collect();
        assert_eq!(
            keys,
            [("cover", "unknown_key"), ("fly", "unknown_action"), ("profile", "unknown_profile"), ("walk", "no_key")],
            "{err:?}"
        );
        assert!(err[0].reason.contains("Banana"), "{err:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert!(reset(&path, "fly").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        // Nothing is made where there was no file.
        let none = dir.join("new.ini");
        assert!(set(&none, &args(&["jump=Nope"])).is_err());
        assert!(!none.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn comments_and_order_stay() {
        let dir = scratch("order");
        let path = dir.join("controls.ini");
        let before = "\
# my keys\r
profile = custom\r
keyboard_driving = 1\r
; walking\r
walk = G   \r
jump = B\r
\r
[extra]\r
cover = Q ; cover\r
sensitivity = 1.50\r
";
        std::fs::write(&path, before).unwrap();
        set(&path, &args(&["jump=Mouse5", "cover=Q, Mouse3"])).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        let expected = before.replace("jump = B", "jump = Mouse5").replace("cover = Q ; cover", "cover = Q, Mouse3");
        assert_eq!(after, expected);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_file_is_made() {
        let dir = scratch("missing");
        let path = dir.join("sub").join("controls.ini");
        let done = set(&path, &args(&["jump=E"])).unwrap();
        assert_eq!(done.path, path);
        let (text, profile) = reread(&path);
        assert_eq!(profile, Profile::Custom);
        assert!(text.contains("jump = E"), "{text}");
        // Made from Classic PC, as the game starts one: the others are its keys.
        assert_eq!(current(&path, "reload"), "Ctrl");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_read_only_file_is_said_and_kept() {
        let dir = scratch("read-only");
        let path = dir.join("controls.ini");
        std::fs::write(&path, "profile = custom\njump = G\n").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms.clone()).unwrap();
        let err = set(&path, &args(&["jump=E"])).unwrap_err();
        assert_eq!(err.len(), 1);
        assert_eq!(err[0].code, "readonly", "{err:?}");
        assert!(err[0].reason.contains("read-only"), "{err:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "profile = custom\njump = G\n");
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reset_gives_back_the_profiles_keys() {
        let dir = scratch("reset");
        let path = dir.join("controls.ini");
        set(&path, &args(&["profile=classic"])).unwrap();
        let classic = std::fs::read_to_string(&path).unwrap();
        // Under Classic PC every key is the preset's already: nothing changes.
        reset(&path, "jump").unwrap();
        assert_eq!(reset(&path, "all").unwrap().profile, "classic");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), classic);
        // Under Modern PC, its keys: the built-in ones.
        set(&path, &args(&["profile=modern"])).unwrap();
        reset(&path, "jump").unwrap();
        assert_eq!(current(&path, "jump"), "Space");
        assert_eq!(reread(&path).1, Profile::Modern);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reset_under_custom_gives_back_classic_pcs_key() {
        let dir = scratch("reset-custom-one");
        let path = dir.join("controls.ini");
        // Classic PC, one key changed: Custom. Reset another: Classic PC's key, not the built-in
        // one (sprint would take Shift, crouch's under Classic PC).
        set(&path, &args(&["profile=classic", "jump=N", "sprint=Y", "right_stick_up=U"])).unwrap();
        let done = reset(&path, "sprint").unwrap();
        assert_eq!(done.profile, "custom");
        assert_eq!(current(&path, "sprint"), "Space");
        assert_eq!(current(&path, "crouch"), "Shift");
        assert_eq!(current(&path, "jump"), "N");
        let text = catalog(&path).unwrap();
        assert!(!text.lines().any(|l| l.starts_with("conflict\t")), "{text}");
        // An action Classic PC leaves to the built-in keys gets those; an alias works.
        reset(&path, "right_stick_up").unwrap();
        assert_eq!(current(&path, "right_stick_up"), "I");
        reset(&path, "x").unwrap();
        assert_eq!(current(&path, "jump"), "B");
        assert_eq!(reread(&path).1, Profile::Custom);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reset_all_under_custom_is_classic_pc_kept_custom() {
        let dir = scratch("reset-custom-all");
        let path = dir.join("controls.ini");
        set(&path, &args(&["profile=classic"])).unwrap();
        let classic = std::fs::read_to_string(&path).unwrap();
        set(&path, &args(&["profile=modern"])).unwrap();
        std::fs::write(&path, "# mine\nsensitivity = 2.00\nprofile = custom\njump = E\nmap = F\nkeyboard_driving = 1\n").unwrap();
        let done = reset(&path, "ALL").unwrap();
        assert_eq!(done.profile, "custom");
        let (text, profile) = reread(&path);
        assert_eq!(profile, Profile::Custom);
        assert!(text.starts_with("# mine\nsensitivity = 2.00\n"), "{text}");
        // Every key Classic PC's, its own lines too (map none, as F10's "Reset to defaults").
        let entries = parse_ini_text(&text);
        let classic_entries = parse_ini_text(&classic);
        for key in super::super::binding_key_names() {
            assert_eq!(entries.get(key), classic_entries.get(key), "{key}");
        }
        assert_eq!(entries.get("map").map(String::as_str), Some("none"));
        let catalogue = catalog(&path).unwrap();
        assert!(!catalogue.lines().any(|l| l.starts_with("conflict\t")), "{catalogue}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_file_is_the_one_given_else_the_games() {
        let dir = scratch("resolve");
        let given = dir.join("given.ini");
        assert_eq!(resolve(Some(&given), &dir.join("settings.ini")), given);
    }
}
