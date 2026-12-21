//! What a crash report must not carry, taken out of every file it holds.
//! In doubt it is taken out: a version hidden costs less than an address
//! shown.
//!
//! * a path, whole, as `<path>`: a folder is often named after a person.
//!   Only paths inside Clancy's and the game's own folders stay, their
//!   beginning as `<clancy>`, `<data>`, `<cache>`, `<logs>` or `<game>`;
//! * the Windows account's name, the profile folder's and the PC's, and
//!   each of their words, in any case and with or without accents;
//! * e-mail, IPv4, IPv6 and MAC addresses, and Windows' account ids (SIDs).
//!
//! Text is searched as it is written: 8-bit or UTF-16 (a file of either, or
//! pieces of one in the other), separators single or doubled. In a binary
//! file (the crash dump) the same things are overwritten with `_`, the
//! file's layout kept; a path there keeps its drive, its separators and a
//! module's file name, which a debugger needs, and Windows' own folder.
//!
//! The issue's public text does not rely on this: it is made of known
//! fields only ([`super::public`]), and passes through here besides.

use std::path::{Path, PathBuf};

use crate::ziplogs::{mask_binary, replace_profile, sanitize_text};

/// Words of an account's or a PC's name that name nobody, and words the
/// logs are full of: masking them would take the logs apart.
const GENERIC_NAMES: [&str; 32] = [
    "user", "users", "admin", "administrator", "owner", "guest", "default", "public", "game", "games", "gamer", "gaming",
    "desktop", "laptop", "notebook", "computer", "windows", "win", "home", "work", "test", "clancy", "max", "min", "ray",
    "frame", "host", "list", "the", "and", "usuario", "station",
];

/// The shortest name or word of a name that is masked.
const SHORTEST_NAME: usize = 3;
/// The shortest name of several words written together (`MariaJose`) that is
/// masked also inside other words (`xXmariajoseXx`).
const SHORTEST_JOINED: usize = 6;

/// The words right before a number of four parts that make it a version
/// (`driver 31.0.15.522`), whole words only.
const VERSION_WORDS: [&str; 10] = ["version", "ver", "v", "build", "driver", "dlss", "fsr", "xess", "streamline", "fidelityfx"];

/// Four-part versions that are not addresses: the game's build.
const NOT_ADDRESSES: [&str; 1] = ["1.0.2.1"];

/// The endings of files a log names: where a path with spaces in its last
/// part ends.
const FILE_ENDINGS: [&str; 34] = [
    "dll", "exe", "asi", "ini", "log", "txt", "json", "toml", "rpf", "zip", "dmp", "png", "jpg", "bin", "dat", "cfg", "sys",
    "pdb", "xml", "lua", "cmd", "bat", "mp4", "bk2", "sav", "pso", "rs", "cc", "cpp", "h", "drv", "part", "bak", "tmp",
];

/// The folders of Clancy a path may go on with after its root.
const CLANCY_FOLDERS: [&str; 6] = ["bin", "logs", "data", "cache", "mods", "shader-replace"];

/// A folder whose paths stay, with the name it is written by.
#[derive(Clone, Debug)]
struct Root {
    /// Its parts, folded; the first is the drive (`c:`).
    parts: Vec<Vec<char>>,
    label: &'static str,
}

/// The folders whose paths may stay, as the command knows them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Folders {
    pub clancy: Option<PathBuf>,
    pub data: Vec<PathBuf>,
    pub cache: Option<PathBuf>,
    pub logs: Option<PathBuf>,
    pub game: Option<PathBuf>,
}

/// One letter of a name: folded, and whether it is outside ASCII (such a
/// letter may be lost, `U+FFFD`, in a text of another encoding).
type Letter = (char, bool);

/// The names to take out, as Windows gives them to the process, and the
/// folders that stay.
#[derive(Clone, Debug, Default)]
pub(crate) struct Redactor {
    profile: Option<String>,
    /// A name's letters, what stands for it, and whether it is masked also
    /// inside other words.
    names: Vec<(Vec<Letter>, &'static str, bool)>,
    roots: Vec<Root>,
}

/// What a piece of text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A path; or the beginning of one that stays, up to its root's end.
    Path,
    Root,
    Other,
}

/// A piece of a text to take out: its bytes, and what stands for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Found {
    from: usize,
    to: usize,
    with: &'static str,
    kind: Kind,
}

/// `c` in lower case and without its accent.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    match c.to_lowercase().next().unwrap_or(c) {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì'..='ï' | 'ī' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'š' | 'ş' | 'ș' => 's',
        'ť' | 'ţ' | 'ț' => 't',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }
}

/// Whether `c` is a letter that goes on a name. (Letters far from the
/// alphabets, which bytes that are no text decode to, do not.)
fn letter(c: char) -> bool {
    c.is_alphabetic() && u32::from(c) < 0x0600
}

fn sep(c: char) -> bool {
    matches!(c, '\\' | '/')
}

fn folded(text: &str) -> Vec<char> {
    text.chars().map(fold).collect()
}

impl Redactor {
    /// The user's profile folder (`USERPROFILE`), account (`USERNAME`) and
    /// PC (`COMPUTERNAME`) of this process.
    pub(crate) fn from_env(folders: &Folders) -> Self {
        let var = |name: &str| std::env::var(name).ok();
        Self::new(crate::ziplogs::own_profile(), var("USERNAME").as_deref(), var("COMPUTERNAME").as_deref(), folders)
    }

    pub(crate) fn new(profile: Option<&str>, user: Option<&str>, computer: Option<&str>, folders: &Folders) -> Self {
        let profile = profile.map(str::trim).filter(|p| !p.is_empty());
        let folder = profile.and_then(|p| p.trim_end_matches(sep).rsplit(sep).next());
        let mut names: Vec<(Vec<Letter>, &'static str, bool)> = Vec::new();
        for (name, with) in [(user, "<user>"), (folder, "<user>"), (computer, "<pc>")] {
            let Some(name) = name.map(str::trim) else { continue };
            // The whole name, its words, and its words without their digits.
            let words = name.split(|c: char| !c.is_alphanumeric()).chain(name.split(|c: char| !c.is_alphabetic()));
            for word in std::iter::once(name).chain(words) {
                let plain: String = folded(word).into_iter().collect();
                if plain.chars().count() < SHORTEST_NAME || GENERIC_NAMES.contains(&plain.as_str()) {
                    continue;
                }
                let letters: Vec<Letter> = word.chars().map(|c| (fold(c), !c.is_ascii())).collect();
                if !names.iter().any(|(n, _, _)| *n == letters) {
                    names.push((letters, with, false));
                }
            }
            // Its words written together, wherever they stand.
            let words: Vec<&str> = name.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).collect();
            let joined: String = words.concat();
            if words.len() >= 2 && joined.chars().count() >= SHORTEST_JOINED {
                let letters: Vec<Letter> = joined.chars().map(|c| (fold(c), !c.is_ascii())).collect();
                names.retain(|(n, _, _)| *n != letters);
                names.push((letters, with, true));
            }
        }
        // The longest first: a whole name before its words.
        names.sort_by_key(|(n, _, _)| std::cmp::Reverse(n.len()));
        let mut roots = Vec::new();
        let clancy = folders.clancy.iter().map(|p| (p, "<clancy>"));
        let data = folders.data.iter().map(|p| (p, "<data>"));
        let rest = [(&folders.cache, "<cache>"), (&folders.logs, "<logs>"), (&folders.game, "<game>")];
        let rest = rest.into_iter().filter_map(|(p, l)| p.as_ref().map(|p| (p, l)));
        for (path, label) in clancy.chain(data).chain(rest) {
            roots.extend(Root::of(path, label, profile));
        }
        roots.sort_by_key(|r: &Root| std::cmp::Reverse(r.parts.len()));
        Self { profile: profile.map(str::to_owned), names, roots }
    }

    /// `input` with everything personal taken out.
    pub(crate) fn text(&self, input: &str) -> String {
        // UTF-16 in an 8-bit text is that text with a zero after each letter.
        let joined;
        let input = if input.contains('\0') {
            joined = input.replace('\0', "");
            joined.as_str()
        } else {
            input
        };
        let mut out = String::with_capacity(input.len());
        for line in input.split_inclusive('\n') {
            // A colour's code (`ESC [ 0 m`) ends in a letter, right before what it colours.
            let plain;
            let line = if line.contains('\u{1b}') {
                plain = super::session::strip_escapes(line);
                plain.as_str()
            } else {
                line
            };
            let mut found = self.find(line);
            found.sort_by_key(|f| (f.from, std::cmp::Reverse(f.to)));
            let (mut copied, mut last_to) = (0, 0);
            for f in found {
                if f.from >= last_to {
                    out.push_str(&line[copied..f.from]);
                    out.push_str(f.with);
                }
                // One that starts inside another is part of it.
                last_to = last_to.max(f.to);
                copied = last_to;
            }
            out.push_str(&line[copied..]);
        }
        // What the search above does not know as a path (escaped as in an
        // address, a short 8.3 name), by the rules of the logs' own zip.
        let out = match &self.profile {
            Some(profile) => replace_profile(&out, profile, true),
            None => out,
        };
        sanitize_text(&out)
    }

    /// Overwrites the same in a binary file with `_`, as UTF-8, as 8-bit
    /// Western text and as UTF-16.
    pub(crate) fn binary(&self, bytes: &mut [u8]) {
        mask_binary(bytes, self.profile.as_deref());
        // (The shortest run of text looked at.)
        const RUN: usize = 5;
        let mut masks: Vec<(usize, usize, bool)> = Vec::new();
        let mut look = |run: &mut String, places: &mut Vec<usize>, end: usize, wide: bool| {
            if places.len() >= RUN {
                self.binary_run(run, places, end, wide, &mut masks);
            }
            run.clear();
            places.clear();
        };
        let (mut run, mut places) = (String::new(), Vec::new());
        // UTF-8.
        let mut at = 0;
        while at < bytes.len() {
            let len = match bytes[at] {
                0x20..=0x7e => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 0,
            };
            match bytes.get(at..at + len).filter(|b| !b.is_empty()).and_then(|b| std::str::from_utf8(b).ok()) {
                Some(c) => {
                    run.push_str(c);
                    places.push(at);
                    at += len;
                }
                None => {
                    look(&mut run, &mut places, at, false);
                    at += 1;
                }
            }
        }
        look(&mut run, &mut places, bytes.len(), false);
        // 8-bit Western text (its letters are the first 256 of Unicode).
        for (at, &b) in bytes.iter().enumerate() {
            if matches!(b, 0x20..=0x7e | 0xa0..=0xff) {
                run.push(char::from(b));
                places.push(at);
            } else {
                look(&mut run, &mut places, at, false);
            }
        }
        look(&mut run, &mut places, bytes.len(), false);
        // UTF-16, from an even and from an odd byte.
        for odd in 0..2 {
            let mut at = odd;
            while at + 1 < bytes.len() {
                let unit = u32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
                match char::from_u32(unit).filter(|c| !c.is_control()) {
                    Some(c) => {
                        run.push(c);
                        places.push(at);
                    }
                    None => look(&mut run, &mut places, at, true),
                }
                at += 2;
            }
            look(&mut run, &mut places, at, true);
        }
        for (from, to, wide) in masks {
            for (i, b) in bytes[from..to].iter_mut().enumerate() {
                *b = if wide && i % 2 == 1 { 0 } else { b'_' };
            }
        }
    }

    /// The bytes to overwrite of one run of text in a binary file: `places`
    /// has each character's byte, `end` the byte after the last.
    fn binary_run(&self, run: &str, places: &[usize], end: usize, wide: bool, masks: &mut Vec<(usize, usize, bool)>) {
        let found = self.find(run);
        if found.is_empty() {
            return;
        }
        let chars: Vec<(usize, char)> = run.char_indices().collect();
        for f in found {
            let first = chars.partition_point(|&(at, _)| at < f.from);
            let last = chars.partition_point(|&(at, _)| at < f.to);
            let mut keep_from = last;
            if f.kind != Kind::Other {
                let text = &run[f.from..f.to];
                if in_windows(text) {
                    continue;
                }
                // The file's own name stays (its people's names are found apart).
                if f.kind == Kind::Path && text.rsplit('.').next().is_some_and(is_file_ending) {
                    keep_from = (first..last).rev().find(|&i| sep(chars[i].1)).map_or(last, |i| i + 1);
                }
            }
            for i in first..keep_from {
                let c = chars[i].1;
                let drive = f.kind != Kind::Other && (c == ':' || chars.get(i + 1).is_some_and(|n| n.1 == ':'));
                if f.kind != Kind::Other && (sep(c) || drive) {
                    continue;
                }
                masks.push((places[i], places.get(i + 1).copied().unwrap_or(end), wide));
            }
        }
    }

    /// Everything to take out of `line`, in no order; pieces may overlap.
    fn find(&self, line: &str) -> Vec<Found> {
        let mut found = Vec::new();
        self.find_paths(line, &mut found);
        find_user_folders(line, &mut found);
        find_emails(line, &mut found);
        find_ids(line, &mut found);
        find_addresses(line, &mut found);
        self.find_names(line, &mut found);
        found
    }

    fn find_names(&self, line: &str, found: &mut Vec<Found>) {
        let mut before: Option<char> = None;
        let mut at = 0;
        while let Some(c) = line[at..].chars().next() {
            // A word starts after no letter, or at a capital after a small
            // letter (`MariaJose`).
            let free = !before.is_some_and(letter) || before.is_some_and(char::is_lowercase) && c.is_uppercase();
            let hit = self
                .names
                .iter()
                .filter(|(_, _, anywhere)| free || *anywhere)
                .find_map(|(name, with, anywhere)| Some((name_end(line, at, name, *anywhere)?, *with)));
            if let Some((to, with)) = hit {
                found.push(Found { from: at, to, with, kind: Kind::Other });
                before = line[..to].chars().next_back();
                at = to;
            } else {
                before = Some(c);
                at += c.len_utf8();
            }
        }
    }

    fn find_paths(&self, line: &str, found: &mut Vec<Found>) {
        let mut at = 0;
        let mut before: Option<char> = None;
        while let Some(c) = line[at..].chars().next() {
            let mut next = at + c.len_utf8();
            let free = !before.is_some_and(|b| b.is_ascii_alphanumeric() || (sep(c) && (sep(b) || matches!(b, '.' | '_' | ')'))));
            // A web address's `//host/` is no path; any other's is (`file:`, `smb:`, `ftp:`...).
            let web = ["http:", "https:"].iter().any(|s| line[..at].to_ascii_lowercase().ends_with(s));
            let url = before == Some(':') && line[at..].starts_with("//") && web;
            let free = free && !url;
            if free && let Some(body) = path_start(line, at) {
                if let Some((root, to)) = self.roots.iter().find_map(|r| Some((r, r.end(line, at)?))) {
                    found.push(Found { from: at, to, with: root.label, kind: Kind::Root });
                    next = to;
                } else {
                    let to = path_end(line, at, body, before);
                    found.push(Found { from: at, to, with: "<path>", kind: Kind::Path });
                    next = to;
                }
            }
            before = line[..next].chars().next_back();
            at = next;
        }
    }
}

/// Where the name ends in `line` if it stands at `at`: the letters alike
/// (case, accents), and no letter after it.
fn name_end(line: &str, at: usize, name: &[Letter], anywhere: bool) -> Option<usize> {
    let mut wanted = name.iter();
    let mut next = wanted.next();
    let mut end = at;
    let mut last = ' ';
    for (i, c) in line[at..].char_indices() {
        // An accent written as a character of its own.
        if ('\u{300}'..='\u{36f}').contains(&c) && i > 0 {
            end = at + i + c.len_utf8();
            continue;
        }
        let Some(&(w, foreign)) = next else {
            // (A word also ends where small letters follow capitals: `KAIQUhelper`.)
            let case_turns = last.is_lowercase() && c.is_uppercase() || last.is_uppercase() && c.is_lowercase();
            return (anywhere || !letter(c) || case_turns).then_some(end);
        };
        if fold(c) != w && !(foreign && c == '\u{fffd}') {
            return None;
        }
        last = c;
        end = at + i + c.len_utf8();
        next = wanted.next();
    }
    next.is_none().then_some(end)
}

impl Root {
    /// The folder `path` as one whose paths may stay; `None` for one that
    /// says nothing of its own: a drive, the profile or a folder over it,
    /// the desktop and the like.
    fn of(path: &Path, label: &'static str, profile: Option<&str>) -> Option<Self> {
        let split = |text: &str| -> Vec<Vec<char>> {
            let text = text.trim_start_matches(r"\\?\");
            text.split(sep).filter(|p| !p.is_empty()).map(folded).collect()
        };
        let parts = split(&path.to_string_lossy());
        let last: String = parts.last()?.iter().collect();
        let common = ["desktop", "documents", "downloads", "onedrive", "users", "home"].contains(&last.as_str());
        let over = profile.is_some_and(|p| split(p).starts_with(&parts));
        let drive = parts[0].len() == 2 && parts[0][1] == ':';
        (drive && parts.len() >= 2 && !common && !over).then_some(Self { parts, label })
    }

    /// Where the root ends in `line` if a path in it starts at `at`.
    fn end(&self, line: &str, at: usize) -> Option<usize> {
        let mut rest = line[at..].char_indices().peekable();
        for (n, part) in self.parts.iter().enumerate() {
            if n > 0 {
                rest.next_if(|&(_, c)| sep(c))?;
                while rest.next_if(|&(_, c)| sep(c)).is_some() {}
            }
            for &w in part {
                rest.next_if(|&(_, c)| fold(c) == w)?;
            }
        }
        let end = rest.peek().map_or(line.len(), |&(i, _)| at + i);
        let after = &line[end..];
        if after.chars().next().is_some_and(|c| !sep(c)) {
            // The folder itself, at the end of what is said; not a longer name.
            return after.starts_with(['"', '\'', ',', ';', ')', '\n', '\r']).then_some(end);
        }
        let first: String = folded(after.trim_start_matches(sep).split(|c: char| sep(c) || c.is_whitespace() || c == '"').next().unwrap_or(""))
            .into_iter()
            .collect();
        let known = match self.label {
            "<clancy>" => first.is_empty() || CLANCY_FOLDERS.contains(&first.as_str()),
            "<data>" => first.is_empty() || (first.len() == 8 && first.bytes().all(|b| b.is_ascii_hexdigit())),
            _ => true,
        };
        known.then_some(end)
    }
}

fn is_file_ending(ending: &str) -> bool {
    FILE_ENDINGS.iter().any(|e| e.eq_ignore_ascii_case(ending))
}

/// Whether a path is in Windows' own folder.
fn in_windows(path: &str) -> bool {
    let mut parts = path.split(sep).filter(|p| !p.is_empty());
    parts.next().is_some_and(|d| d.ends_with(':')) && parts.next().is_some_and(|p| p.eq_ignore_ascii_case("windows"))
}

/// Whether an absolute path starts at `at`, and where its first folder's
/// name does: a drive (`C:\`), a share (`\\server`), a device
/// (`\Device\`), a variable (`%APPDATA%\`) or a Unix path of two parts.
fn path_start(line: &str, at: usize) -> Option<usize> {
    let rest = &line[at..];
    let b = rest.as_bytes();
    let after_seps = |from: usize| from + rest[from..].chars().take_while(|&c| sep(c)).count();
    if b[0].is_ascii_alphabetic() && b.get(1) == Some(&b':') && b.get(2).is_some_and(|&c| sep(char::from(c))) {
        return Some(at + after_seps(2));
    }
    if b[0] == b'%' {
        let name = b[1..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
        let end = 1 + name + 1;
        return (name > 1 && b.get(end - 1) == Some(&b'%') && b.get(end).is_some_and(|&c| sep(char::from(c)))).then(|| at + after_seps(end));
    }
    if b[0] == b'\\' {
        let body = after_seps(0);
        let word = rest[body..].chars().next().is_some_and(|c| c.is_alphanumeric());
        let starts = |w: &str| rest[body..].get(..w.len()).is_some_and(|r| r.eq_ignore_ascii_case(w));
        if (body >= 2 && word) || starts("device\\") || starts("?\\unc\\") || starts("?\\volume") {
            return Some(at + body);
        }
        return None;
    }
    if b[0] == b'/' && b.get(1) == Some(&b'/') {
        // A share written with `/` (`//NAS/Jogos/x`).
        let host = rest[2..].chars().take_while(|&c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '$')).map(char::len_utf8).sum::<usize>();
        return (host > 0 && b.get(2 + host) == Some(&b'/')).then_some(at + 2);
    }
    if b[0] == b'/' {
        let first = rest[1..].chars().take_while(|&c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-')).map(char::len_utf8).sum::<usize>();
        return (first > 0 && b.get(1 + first) == Some(&b'/')).then_some(at + 1);
    }
    None
}

/// Where the path that starts at `at` (its first folder at `body`) ends. A
/// folder's name may hold spaces, so it goes on as long as a separator
/// follows, and in its last part up to a file's ending, else as far as the
/// sentence: too much rather than too little.
fn path_end(line: &str, at: usize, body: usize, before: Option<char>) -> usize {
    if let Some(quote) = before.filter(|q| matches!(q, '"' | '\'' | '`'))
        && let Some(len) = line[at..].find(quote)
    {
        return at + len;
    }
    let mut stop = line.len();
    let mut previous = ' ';
    for (i, c) in line[body..].char_indices() {
        let here = body + i;
        let new_word = previous.is_whitespace() || matches!(previous, '(' | '[' | '=' | ',');
        if c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '*' | '?' | ';') {
            stop = here;
            break;
        }
        // Another path, or the next field of the line (`name=`).
        if new_word && i > 0 && (path_start(line, here).is_some() || field_starts(&line[here..])) {
            stop = here;
            break;
        }
        previous = c;
    }
    let region = &line[body..stop];
    let last = body + region.char_indices().filter(|&(_, c)| sep(c)).last().map_or(0, |(i, _)| i + 1);
    let rest = &line[last..stop];
    // The last part: a file's name ends with its ending.
    let mut end = 0;
    for (n, word) in rest.split_inclusive([' ', ',', ')', ':', ']']).enumerate() {
        let bare = word.trim_end_matches([' ', ',', ')', ':', ']', '.', '\'']);
        end += word.len();
        if let Some((_, ending)) = bare.rsplit_once('.')
            && is_file_ending(ending)
        {
            return last + end - word.len() + bare.len();
        }
        if word.ends_with([',', ')', ':', ']']) || n > 12 {
            return last + end - 1;
        }
    }
    last + rest.trim_end().len()
}

/// Whether `text` starts with a log line's field (`name=`).
fn field_starts(text: &str) -> bool {
    let name = text.bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')).count();
    name > 0 && text.as_bytes().get(name) == Some(&b'=')
}

/// A user's folder in a path that is not whole (`Users\Alice\x`,
/// `...\home/alice`): the name.
fn find_user_folders(line: &str, found: &mut Vec<Found>) {
    for parent in ["users", "home"] {
        let mut from = 0;
        while let Some(at) = find_ignoring_case(&line[from..], parent).map(|i| from + i) {
            from = at + parent.len();
            let free = !line[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_');
            let seps = line[from..].chars().take_while(|&c| sep(c)).count();
            if !free || seps == 0 {
                continue;
            }
            let name = from + seps;
            let len = line[name..].find(|c: char| sep(c) || c.is_control() || matches!(c, '"' | '<' | '>' | '|' | ':' | ',' | ';')).unwrap_or(line.len() - name);
            // With no folder after it, the name is the next word.
            let len = if line[name + len..].starts_with(sep) { len } else { line[name..name + len].find(' ').unwrap_or(len) };
            if len > 0 {
                found.push(Found { from: name, to: name + len, with: "<user>", kind: Kind::Other });
            }
            from = name + len;
        }
    }
}

fn find_ignoring_case(text: &str, word: &str) -> Option<usize> {
    text.as_bytes().windows(word.len()).position(|w| w.eq_ignore_ascii_case(word.as_bytes()))
}

/// E-mail addresses (`name@host.tld`), letters of any alphabet in the name.
fn find_emails(line: &str, found: &mut Vec<Found>) {
    let local = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-' | '\u{fffd}');
    let domain = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-');
    for (at, _) in line.match_indices('@') {
        let from = at - line[..at].chars().rev().take_while(|&c| local(c)).map(char::len_utf8).sum::<usize>();
        let host_len = line[at + 1..].chars().take_while(|&c| domain(c)).map(char::len_utf8).sum::<usize>();
        let host = line[at + 1..at + 1 + host_len].trim_end_matches(['.', '-']);
        let tld = host.rsplit('.').next().unwrap_or("");
        if from < at && host.contains('.') && tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic) {
            found.push(Found { from, to: at + 1 + host.len(), with: "<email>", kind: Kind::Other });
        }
    }
}

/// Windows' account ids (`S-1-5-21-...`) and MAC addresses.
fn find_ids(line: &str, found: &mut Vec<Found>) {
    let b = line.as_bytes();
    let free = |at: usize| at == 0 || !b[at - 1].is_ascii_alphanumeric();
    for at in 0..b.len() {
        if matches!(b[at], b's' | b'S') && b[at + 1..].starts_with(b"-1-") && free(at) {
            let to = at + 1 + b[at + 1..].iter().take_while(|c| c.is_ascii_digit() || **c == b'-').count();
            found.push(Found { from: at, to, with: "<sid>", kind: Kind::Other });
        }
        if b[at].is_ascii_hexdigit()
            && free(at)
            && let Some(mac) = b.get(at..at + 17)
            && matches!(mac[2], b':' | b'-')
            && mac.iter().enumerate().all(|(i, &c)| if i % 3 == 2 { c == mac[2] } else { c.is_ascii_hexdigit() })
            && !b.get(at + 17).is_some_and(|&c| c.is_ascii_alphanumeric() || c == mac[2])
        {
            found.push(Found { from: at, to: at + 17, with: "<mac>", kind: Kind::Other });
        }
    }
}

/// Whether the word right before `at` makes the number there a version
/// ([`VERSION_WORDS`]).
fn after_version_word(line: &str, at: usize) -> bool {
    let b = line.as_bytes();
    let gap = b[..at].iter().rev().take_while(|c| matches!(c, b' ' | b'=' | b':' | b'"')).count();
    let end = at - gap;
    let from = end - b[..end].iter().rev().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')).count();
    gap <= 2 && VERSION_WORDS.iter().any(|w| w.as_bytes().eq_ignore_ascii_case(&b[from..end]))
}

/// IP addresses, wherever they stand (after `:`, `=` or a letter too).
fn find_addresses(line: &str, found: &mut Vec<Found>) {
    let b = line.as_bytes();
    // IPv4: four numbers of 0 to 255, not a piece of a longer one.
    let mut at = 0;
    while at < b.len() {
        let len = b[at..].iter().take_while(|c| c.is_ascii_digit() || **c == b'.').count();
        if len == 0 || b[at] == b'.' {
            at += 1;
            continue;
        }
        let token = line[at..at + len].trim_end_matches('.');
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() == 4
            && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.parse::<u16>().is_ok_and(|n| n <= 255))
            && !NOT_ADDRESSES.contains(&token)
            && !after_version_word(line, at)
        {
            found.push(Found { from: at, to: at + token.len(), with: "<ip>", kind: Kind::Other });
        }
        at += len;
    }
    // IPv6: what parses as one, written with `::` or in eight groups, from
    // the start of a word or after a `:`.
    let in_v6 = |c: u8| c.is_ascii_hexdigit() || matches!(c, b':' | b'.');
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let mut at = 0;
    while at < b.len() {
        let len = b[at..].iter().take_while(|&&c| in_v6(c)).count();
        if len < 3 || b[at..at + len].iter().filter(|c| **c == b':').count() < 2 {
            at += len.max(1);
            continue;
        }
        let end = at + len;
        let start = (at..end).filter(|&s| s == at || b[s - 1] == b':').find_map(|s| {
            if s > 0 && word(b[s - 1]) {
                return None;
            }
            let token = line[s..end].trim_end_matches('.');
            let token = if token.ends_with("::") { token } else { token.trim_end_matches(':') };
            let ended = !b.get(s + token.len()).is_some_and(|&c| word(c));
            let written = token.contains("::") || token.matches(':').count() == 7;
            let ip = token.parse::<std::net::Ipv6Addr>().ok()?;
            (ended && written && !ip.is_loopback() && !ip.is_unspecified()).then_some((s, s + token.len()))
        });
        if let Some((from, mut to)) = start {
            // Its interface (`%12`).
            if b.get(to) == Some(&b'%') {
                to += 1 + b[to + 1..].iter().take_while(|c| c.is_ascii_alphanumeric()).count();
            }
            found.push(Found { from, to, with: "<ip>", kind: Kind::Other });
        }
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> Folders {
        Folders {
            clancy: Some(r"D:\Jogos do Zé\Clancy".into()),
            data: vec![r"D:\Jogos do Zé\Clancy\data".into()],
            game: Some(r"E:\Dump".into()),
            ..Folders::default()
        }
    }

    fn alice() -> Redactor {
        Redactor::new(Some(r"C:\Users\Alice"), Some("Alice"), Some("DESKTOP-7QK2M1"), &folders())
    }

    fn nobody() -> Redactor {
        Redactor::new(None, None, None, &Folders::default())
    }

    #[test]
    fn a_path_outside_clancy_and_the_game_goes_whole() {
        let r = alice();
        for (line, want) in [
            (r"loaded D:\Maria Silva\Mods\a.asi ok", "loaded <path> ok"),
            (r"D:\Fulana_Souza\x.dll", "<path>"),
            (r"file C:\Users\Alice\Desktop\notes about me.txt was read", "file <path> was read"),
            (r#"path="E:\Fotos da Ana\b" size=3"#, r#"path="<path>" size=3"#),
            (r"from=D:/a b/c.dll to=D:\\d e\\f.dll n=1", "from=<path> to=<path> n=1"),
            (r"open \\NAS-SILVA\fotos\x.png failed", "open <path> failed"),
            (r"open \\\\nas\\fotos\\x.png failed", "open <path> failed"),
            (r"\\?\C:\Users\Bob\x.log", r"\\?\<path>"),
            (r"in /home/bob/.wine/x.log now", "in <path> now"),
            ("share //NAS-CASA/Jogos/GTA V ok", "share <path>"),
            ("share //NAS-CASA/Jogos/x.rpf ok", "share <path> ok"),
            ("at file://NAS-CASA/share/x.ini", "at file:<path>"),
            ("at smb://NAS-CASA/Jogos/x.rpf ok", "at smb:<path> ok"),
            (r"Breakpad:c:\code\xbox\a.cc:12:said", "Breakpad:<path>:12:said"),
            (r"%APPDATA%\Maria\x.ini", "<path>"),
            (r"folder D:\Maria Silva", "folder <path>"),
            (r"folder D:\Maria Silva: not there", "folder <path>: not there"),
            (r"(C:\WINDOWS\SYSTEM32\WINMM.dll)", "(<path>)"),
            (r"at C:\a\b.dll, D:\c\d.dll", "at <path>, <path>"),
            // A folder beside the game's, a longer name than Clancy's, and one Clancy does not make.
            (r"E:\Dump2\Maria\x.rpf", "<path>"),
            (r"D:\Jogos do Zé\Clancy do Pedro\bin\x.dll", "<path>"),
            (r"D:\Jogos do Zé\Clancy\Maria\x.dll", "<path>"),
        ] {
            assert_eq!(r.text(line), want, "{line}");
        }
    }

    #[test]
    fn paths_of_clancy_and_the_game_stay_without_their_beginning() {
        let r = alice();
        assert_eq!(
            r.text(r"settings: D:\Jogos do Zé\Clancy\data\7952987A\settings.ini line 33: unknown key"),
            r"settings: <data>\7952987A\settings.ini line 33: unknown key"
        );
        assert_eq!(r.text(r"d:/jogos do zé/clancy/bin/controls.ini entries=2"), r"<clancy>/bin/controls.ini entries=2");
        assert_eq!(r.text(r"D:\\Jogos do Zé\\Clancy\\bin\\x.dll"), r"<clancy>\\bin\\x.dll");
        assert_eq!(r.text(r"E:\Dump\levels.rpf at 12, damaged"), r"<game>\levels.rpf at 12, damaged");
        assert_eq!(r.text(r"E:\Dump\Alice\x.rpf"), r"<game>\<user>\x.rpf");
        // A folder that says nothing of its own is no root.
        let loose = Folders { clancy: Some(r"C:\Users\Alice\Desktop".into()), game: Some(r"E:\".into()), ..Folders::default() };
        let r = Redactor::new(Some(r"C:\Users\Alice"), Some("Alice"), None, &loose);
        assert_eq!(r.text(r"C:\Users\Alice\Desktop\bin\x.dll E:\Ana\y.dll"), "<path> <path>");
    }

    #[test]
    fn what_is_no_path_stays() {
        let r = alice();
        for line in [
            r"on \\.\DISPLAY1 now",
            "breadcrumbs (done/count, list) and/or 3/4",
            "read-write 0x7ff8a0 at 13:46:13 the frame",
            "clancy_gpu::host: https://github.com/x/y and http://a.b/c/d",
            "[a\\nb]",
        ] {
            assert_eq!(r.text(line), line, "{line}");
        }
    }

    #[test]
    fn names_go_in_any_case_accent_and_company() {
        let r = alice();
        assert_eq!(r.text("signed in as alice on DESKTOP-7QK2M1."), "signed in as <user> on <pc>.");
        assert_eq!(r.text("alice2024 Alice_x _ALICE 7QK2M1"), "<user>2024 <user>_x _<user> <pc>");
        assert_eq!(r.text("Alicea Malice desktop"), "Alicea Malice desktop");
        assert_eq!(r.text("AliceMod.asi Malice"), "<user>Mod.asi Malice");
        // A one-word name in capitals glued to small letters.
        let k = Redactor::new(Some(r"C:\Users\kaiqu"), None, None, &Folders::default());
        assert_eq!(k.text("KAIQUhelper.dll JOAOmod kaiquhelper"), "<user>helper.dll JOAOmod kaiquhelper");
        // A name of several words, written together, wherever it stands.
        let m = Redactor::new(Some(r"C:\Users\majos"), Some("Maria José"), Some("PC-DA-MARIA"), &Folders::default());
        for (line, want) in [
            ("player = MariaJose", "player = <user>"),
            ("xXmariajoseXx MariaJ0se", "xX<user>Xx <user>J0se"),
            ("MariaJoseMod.asi MariaPhotos.exe", "<user>Mod.asi <user>Photos.exe"),
            ("majos PC-DA-MARIA", "<user> <pc>"),
        ] {
            assert_eq!(m.text(line), want, "{line}");
        }
        let j = Redactor::new(Some(r"C:\Users\joaos"), Some("João Silva"), Some("JOAO-PC"), &Folders::default());
        for (line, want) in [
            ("JOÃO SILVA", "<user>"),
            ("joao, silva", "<user>, <user>"),
            ("Joa\u{303}o x", "<user> x"),
            ("Jo\u{fffd}o x", "<user> x"),
            ("joaos", "<user>"),
            ("JOAO-PC", "<pc>"),
        ] {
            assert_eq!(j.text(line), want, "{line}");
        }
        let u = Redactor::new(None, Some("Женя"), None, &Folders::default());
        assert_eq!(u.text("user ЖЕНЯ here"), "user <user> here");
        // A generic or a too short name masks nothing.
        let g = Redactor::new(None, Some("User"), Some("PC"), &Folders::default());
        assert_eq!(g.text("the user's PC"), "the user's PC");
        let m = Redactor::new(None, Some("Max"), None, &Folders::default());
        assert_eq!(m.text("max_nits=603"), "max_nits=603");
    }

    #[test]
    fn addresses_go_wherever_they_stand() {
        let r = nobody();
        for (line, want) in [
            ("server 83.12.4.9", "server <ip>"),
            ("receiver 83.12.4.9 over 10.0.0.5.", "receiver <ip> over <ip>."),
            ("recv=83.12.4.9", "recv=<ip>"),
            ("peer:83.12.4.9 ip:83.12.4.9:3074", "peer:<ip> ip:<ip>:3074"),
            ("driver update from 83.12.4.9", "driver update from <ip>"),
            ("runtime: 52.112.4.3 sdk 83.12.4.9 windows 10.0.0.5 dll 83.12.4.10", "runtime: <ip> sdk <ip> windows <ip> dll <ip>"),
            ("host83.12.4.9 [83.12.4.9] /83.12.4.9", "host<ip> [<ip>] /<ip>"),
            ("::ffff:83.12.4.9", "<ip>"),
            ("v6 fe80::1c2b:3d4e:5f60:7a8b%12 and 2001:db8:0:0:0:0:2:1", "v6 <ip> and <ip>"),
            ("peer:fe80::1c2b, ip=2001:db8::1 [2001:db8::]", "peer:<ip>, ip=<ip> [<ip>]"),
            ("mac aa:bb:cc:dd:ee:ff or AA-BB-CC-DD-EE-FF", "mac <mac> or <mac>"),
            ("S-1-5-21-1004336348-1177238915-682003330-1001 x", "<sid> x"),
            ("mail joão.silva+x@example.co.uk, <a@b.io>", "mail <email>, <<email>>"),
        ] {
            assert_eq!(r.text(line), want, "{line}");
        }
    }

    #[test]
    fn versions_times_and_the_rest_stay() {
        let r = nobody();
        for line in [
            "driver 32.0.21.1 ok",
            "driver=31.0.15.522, driver 32.0.32029.2010",
            "Build 1.0.2.1 only",
            "title 1.0.2.1",
            "the version 4.1.2.0 runs, v4.1.2.0",
            "2026-12-15T23:10:23.078995Z INFO",
            "at 13:46:13 the frame",
            "clancy_gpu::host: device, bvh::add, crate::face",
            "rax 0x7ff8a0 rbx ::",
            "256.1.1.1 and 1.2.3 and 1.2.3.4.5",
            "::1 and ::",
            "a@localhost x@1.2 @example.com frame @ 60.0",
            "code c4 c1 7a 11 0f",
        ] {
            assert_eq!(r.text(line), line, "{line}");
        }
    }

    #[test]
    fn a_coloured_log_is_read_without_its_colours() {
        let line = "\u{1b}[2m2026-12-15T23:10:23Z\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m x: read \u{1b}[3mpath\u{1b}[0m\u{1b}[2m=\u{1b}[0mG:\\Ana e Bob\\x.dll \u{1b}[3mby\u{1b}[0m=\u{1b}[1mAlice\u{1b}[0m at \u{1b}[0m83.12.4.9";
        assert_eq!(alice().text(line), "2026-12-15T23:10:23Z  WARN x: read path=<path> by=<user> at <ip>");
    }

    #[test]
    fn utf_16_in_an_8_bit_log_is_read() {
        let r = alice();
        let mixed: String = "said Alice 83.12.4.9\n".chars().flat_map(|c| [c, '\0']).collect();
        assert_eq!(r.text(&format!("a line\n{mixed}")), "a line\nsaid <user> <ip>\n");
    }

    fn utf16(t: &str) -> Vec<u8> {
        t.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// `text` as the dump would hold it, 8-bit, Western and UTF-16, at an
    /// even and an odd byte; and what is left of each.
    fn in_dump(r: &Redactor, text: &str) -> Vec<String> {
        let western: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect();
        let mut left = Vec::new();
        for pad in [2usize, 3] {
            for (wide, data) in [(false, Some(text.as_bytes().to_vec())), (false, western.clone()), (true, Some(utf16(text)))] {
                let Some(data) = data else { continue };
                let mut bytes = vec![0u8; pad];
                bytes.extend(&data);
                bytes.extend([0, 0, 1, 2]);
                let len = bytes.len();
                r.binary(&mut bytes);
                assert_eq!(bytes.len(), len);
                assert_eq!((&bytes[..pad], &bytes[len - 4..]), (&vec![0u8; pad][..], &[0, 0, 1, 2][..]));
                let body = &bytes[pad..len - 4];
                left.push(if wide {
                    String::from_utf16_lossy(&body.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
                } else {
                    String::from_utf8_lossy(body).into_owned()
                });
            }
        }
        left
    }

    #[test]
    fn a_dump_loses_the_same_in_every_encoding() {
        let j = Redactor::new(Some(r"C:\Users\João"), Some("João"), Some("DESKTOP-7QK2M1"), &folders());
        for text in ["by João now", "by JOÃO now", r"C:\\Users\\João\\x", "peer 83.12.4.9 up", "mail joana@mail.com x", "id S-1-5-21-77-88-1001 x", r"D:\Maria Silva\Mods\a"] {
            for left in in_dump(&j, text) {
                let low = left.to_lowercase();
                for gone in ["joão", "jo\u{e3}o", "83.12", "joana", "mail.com", "s-1-5", "maria", "silva", "mods"] {
                    assert!(!low.contains(gone), "{text}: {left}");
                }
            }
        }
    }

    #[test]
    fn a_dump_keeps_the_modules_names() {
        let r = alice();
        for left in in_dump(&r, r"D:\Maria Silva\Mods\hook.asi") {
            assert_eq!(left, r"D:\___________\____\hook.asi");
        }
        for left in in_dump(&r, r"C:\Windows\System32\ntdll.dll") {
            assert_eq!(left, r"C:\Windows\System32\ntdll.dll");
        }
        for left in in_dump(&r, r"D:\x\Alice Mod.dll") {
            assert_eq!(left, r"D:\_\_____ Mod.dll");
        }
        let numbers: Vec<u8> = (0..4096u32).flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()).collect();
        let mut same = numbers.clone();
        r.binary(&mut same);
        assert_eq!(same, numbers, "data that is no text is left alone");
    }
}
