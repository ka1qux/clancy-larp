//! What a crash report must not carry, taken out of every file it holds:
//! the user's profile folder (written `%USERPROFILE%`), other users'
//! folders (`C:\Users\<user>`), the Windows account's name and the PC's
//! name where they stand as words (`<user>`, `<pc>`), e-mail addresses
//! (`<email>`) and IP addresses (`<ip>`). In a binary file (the crash dump)
//! the same names are overwritten with `_`, the file's layout kept.

use crate::ziplogs::{mask_binary, replace_profile, sanitize_text};

/// Account names that name nobody: left as they are, since masking them
/// would mask the word everywhere in the logs (`user`, `game`).
const GENERIC_NAMES: [&str; 10] =
    ["user", "users", "admin", "administrator", "owner", "guest", "default", "public", "pc", "game"];

/// The shortest account or PC name masked as a word: a shorter one would
/// mask pieces of ordinary words and numbers.
const SHORTEST_NAME: usize = 3;

/// The words before an IPv4-like number that make it a version instead
/// (`driver 31.0.15.5222`, `build 1.0.2.1`), looked for in the few bytes
/// before it.
const VERSION_WORDS: [&str; 6] = ["version", "build", "driver", "ver ", "runs=", "v="];

/// Four-part versions that look like IPv4 addresses and are not: the
/// game's build.
const NOT_ADDRESSES: [&str; 1] = ["1.0.2.1"];

/// The names to take out, as Windows gives them to the process.
#[derive(Clone, Debug, Default)]
pub(crate) struct Redactor {
    profile: Option<String>,
    user: Option<String>,
    computer: Option<String>,
}

impl Redactor {
    /// The user's profile folder (`USERPROFILE`), account (`USERNAME`) and
    /// PC (`COMPUTERNAME`) of this process.
    pub(crate) fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        Self::new(crate::ziplogs::own_profile(), var("USERNAME").as_deref(), var("COMPUTERNAME").as_deref())
    }

    pub(crate) fn new(profile: Option<&str>, user: Option<&str>, computer: Option<&str>) -> Self {
        let name = |n: Option<&str>| {
            n.map(str::trim)
                .filter(|n| n.chars().count() >= SHORTEST_NAME)
                .filter(|n| !GENERIC_NAMES.iter().any(|g| g.eq_ignore_ascii_case(n)))
                .map(str::to_owned)
        };
        Self {
            profile: profile.map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned),
            user: name(user),
            computer: name(computer),
        }
    }

    /// `input` with every personal name and address taken out.
    pub(crate) fn text(&self, input: &str) -> String {
        let mut text = match &self.profile {
            Some(profile) => replace_profile(input, profile, true),
            None => input.to_owned(),
        };
        // E-mail addresses first: an address that starts with the account's
        // name is still one.
        text = mask_emails(&sanitize_text(&text));
        if let Some(user) = &self.user {
            text = mask_word(&text, user, "<user>");
        }
        if let Some(computer) = &self.computer {
            text = mask_word(&text, computer, "<pc>");
        }
        mask_ips(&text)
    }

    /// Overwrites the user's folder names, the account's name and the PC's
    /// name in a binary file, as 8-bit and as UTF-16 text, with `_`.
    pub(crate) fn binary(&self, bytes: &mut [u8]) {
        mask_binary(bytes, self.profile.as_deref());
        for word in [&self.user, &self.computer].into_iter().flatten() {
            mask_word_binary(bytes, word);
        }
    }
}

/// Whether `c` continues a name (a word's character, or `_`).
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `word` ends in `text` if `text` starts with it, compared without
/// regard to case.
fn starts_with_word(text: &str, word: &str) -> Option<usize> {
    let mut rest = text.char_indices();
    let mut end = 0;
    for wanted in word.chars() {
        let (at, found) = rest.next()?;
        if !found.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
        end = at + found.len_utf8();
    }
    Some(end)
}

/// `text` with `word` replaced by `with` wherever it stands as a whole
/// word, in any case.
pub(crate) fn mask_word(text: &str, word: &str, with: &str) -> String {
    if word.is_empty() {
        return text.to_owned();
    }
    let first: Vec<char> = word.chars().next().map(|c| c.to_lowercase().collect()).unwrap_or_default();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut previous: Option<char> = None;
    for (at, c) in text.char_indices() {
        let before = previous;
        previous = Some(c);
        if at < copied || before.is_some_and(word_char) {
            continue;
        }
        if !c.to_lowercase().eq(first.iter().copied()) {
            continue;
        }
        if let Some(len) = starts_with_word(&text[at..], word)
            && !text[at + len..].chars().next().is_some_and(word_char)
        {
            out.push_str(&text[copied..at]);
            out.push_str(with);
            copied = at + len;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// [`mask_word`] in a binary file, as 8-bit text (an ASCII `word` only) and
/// as UTF-16 little-endian, ASCII letters in any case; each character
/// overwritten with `_`.
fn mask_word_binary(bytes: &mut [u8], word: &str) {
    let units: Vec<u16> = word.encode_utf16().collect();
    let lower = |u: u16| if (u16::from(b'A')..=u16::from(b'Z')).contains(&u) { u + 32 } else { u };
    let is_word = |u: u16| u < 0x80 && ((u as u8).is_ascii_alphanumeric() || u == u16::from(b'_'));
    for width in [1usize, 2] {
        if width == 1 && !word.is_ascii() {
            continue;
        }
        let unit = |bytes: &[u8], at: usize| -> Option<u16> {
            match width {
                1 => bytes.get(at).map(|&b| u16::from(b)),
                _ => Some(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?])),
            }
        };
        let span = units.len() * width;
        let mut at = 0;
        while at + span <= bytes.len() {
            let matches = units.iter().enumerate().all(|(i, &w)| unit(bytes, at + i * width).map(lower) == Some(lower(w)));
            let before = at.checked_sub(width).and_then(|b| unit(bytes, b));
            let after = unit(bytes, at + span);
            if matches && !before.is_some_and(is_word) && !after.is_some_and(is_word) {
                for c in bytes[at..at + span].chunks_exact_mut(width) {
                    c[0] = b'_';
                    if width == 2 {
                        c[1] = 0;
                    }
                }
                at += span;
            } else {
                at += 1;
            }
        }
    }
}

/// `text` with every e-mail address (`name@host.tld`) replaced by `<email>`.
pub(crate) fn mask_emails(text: &str) -> String {
    let local = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-');
    let domain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in text.match_indices('@') {
        if at < copied {
            continue;
        }
        let start = text[..at].char_indices().rev().take_while(|&(_, c)| local(c)).last().map_or(at, |(i, _)| i);
        let host_len = text[at + 1..].chars().take_while(|&c| domain(c)).map(char::len_utf8).sum::<usize>();
        let host = text[at + 1..at + 1 + host_len].trim_end_matches(['.', '-']);
        let tld = host.rsplit('.').next().unwrap_or("");
        let start = start.max(copied);
        if start == at || !host.contains('.') || tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        out.push_str(&text[copied..start]);
        out.push_str("<email>");
        copied = at + 1 + host.len();
    }
    out.push_str(&text[copied..]);
    out
}

/// Whether the number at `at` in `text` follows a word that makes it a
/// version ([`VERSION_WORDS`]).
fn after_version_word(text: &str, at: usize) -> bool {
    let mut from = at.saturating_sub(16);
    while !text.is_char_boundary(from) {
        from -= 1;
    }
    let before = text[from..at].to_ascii_lowercase();
    VERSION_WORDS.iter().any(|w| before.contains(w))
}

/// Whether `token` is an IPv4 address: four numbers of 0 to 255.
fn is_ipv4(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n <= 255))
}

/// Whether `token` is an IPv6 address worth taking out: one that parses,
/// written with `::` or all eight groups (a time `13:46:13` is neither),
/// and not the loopback or unspecified address.
fn is_ipv6(token: &str) -> bool {
    let colons = token.matches(':').count();
    if !(token.contains("::") && colons >= 2 || colons == 7) {
        return false;
    }
    token
        .parse::<std::net::Ipv6Addr>()
        .is_ok_and(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

/// `text` with every IP address, v4 and v6, replaced by `<ip>`; a version
/// written like one ([`VERSION_WORDS`], [`NOT_ADDRESSES`]) is left.
pub(crate) fn mask_ips(text: &str) -> String {
    let bytes = text.as_bytes();
    // The end of the run of bytes from `at` that `take` takes.
    let run = |at: usize, take: fn(u8) -> bool| at + bytes[at..].iter().take_while(|&&b| take(b)).count();
    // Whether a token ending at `end` ends there (no name goes on after it).
    let ends = |end: usize| bytes.get(end).is_none_or(|&b| !(b.is_ascii_alphanumeric() || b == b'_'));
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        let free = at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || matches!(bytes[at - 1], b'_' | b'.' | b':'));
        if !(free && (c.is_ascii_hexdigit() || c == b':')) {
            at += 1;
            continue;
        }
        // IPv4 (a port after it stays), else IPv6.
        let v4 = text[at..run(at, |b| b.is_ascii_digit() || b == b'.')].trim_end_matches('.');
        let v6_end = run(at, |b| b.is_ascii_hexdigit() || matches!(b, b'.' | b':'));
        let v6 = text[at..v6_end].trim_end_matches(['.', ':']);
        let found = if is_ipv4(v4) && ends(at + v4.len()) && !NOT_ADDRESSES.contains(&v4) && !after_version_word(text, at) {
            Some(v4.len())
        } else if is_ipv6(v6) && ends(at + v6.len()) {
            Some(v6.len())
        } else {
            None
        };
        match found {
            Some(len) => {
                out.push_str(&text[copied..at]);
                out.push_str("<ip>");
                copied = at + len;
                at += len;
            }
            None => at = v6_end.max(at + 1),
        }
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alice() -> Redactor {
        Redactor::new(Some(r"C:\Users\Alice"), Some("Alice"), Some("DESKTOP-7QK2M1"))
    }

    #[test]
    fn the_profile_folder_becomes_userprofile() {
        let r = alice();
        assert_eq!(
            r.text(r"settings: C:\Users\Alice\Desktop\Clancy\data\7952987A\settings.ini line 33"),
            r"settings: %USERPROFILE%\Desktop\Clancy\data\7952987A\settings.ini line 33"
        );
        assert_eq!(r.text(r"c:/users/ALICE/x and C:\\Users\\Alice\\y"), r"%USERPROFILE%/x and %USERPROFILE%\\y");
        // A profile outside `Users`, by its exact path.
        let d = Redactor::new(Some(r"D:\Profiles\Alice"), None, None);
        assert_eq!(d.text(r"D:\Profiles\Alice\AppData\Local\clancy"), r"%USERPROFILE%\AppData\Local\clancy");
        // Another user's folder: the name alone.
        assert_eq!(r.text(r"C:\Users\Bob\x"), r"C:\Users\<user>\x");
    }

    #[test]
    fn the_account_and_the_pc_are_masked_as_words() {
        let r = alice();
        assert_eq!(r.text("signed in as alice on DESKTOP-7QK2M1."), "signed in as <user> on <pc>.");
        assert_eq!(r.text(r"\\desktop-7qk2m1\share"), r"\\<pc>\share");
        // Longer words that only start alike stay.
        assert_eq!(r.text("Alice2 Alicea DESKTOP-7QK2M12 Malice"), "Alice2 Alicea DESKTOP-7QK2M12 Malice");
        // A generic or a too short account name masks nothing.
        let g = Redactor::new(None, Some("User"), Some("PC"));
        assert_eq!(g.text("the user's PC"), "the user's PC");
        let s = Redactor::new(None, Some("Al"), None);
        assert_eq!(s.text("Al ran"), "Al ran");
        // Unicode names, in any case.
        let u = Redactor::new(None, Some("Женя"), None);
        assert_eq!(u.text("user ЖЕНЯ here"), "user <user> here");
    }

    #[test]
    fn emails_are_masked() {
        let r = Redactor::default();
        assert_eq!(r.text("mail john.doe+x@example.co.uk, please"), "mail <email>, please");
        assert_eq!(r.text("<a@b.io>"), "<<email>>");
        // Not addresses: no dot in the host, a numeric end, nothing before @.
        for text in ["a@localhost", "x@1.2", "@example.com", "frame @ 60.0", "rx@0x10"] {
            assert_eq!(r.text(text), text, "{text}");
        }
    }

    #[test]
    fn ip_addresses_are_masked_and_versions_are_not() {
        let r = Redactor::default();
        assert_eq!(r.text("connect 192.168.1.20:3074 failed"), "connect <ip>:3074 failed");
        assert_eq!(r.text("peer=10.0.0.5."), "peer=<ip>.");
        assert_eq!(r.text("v6 fe80::1c2b:3d4e:5f60:7a8b%12 and 2001:db8:0:0:0:0:2:1"), "v6 <ip>%12 and <ip>");
        for text in [
            "driver 32.0.21.1 ok",
            "Build 1.0.2.1 only",
            "title 1.0.2.1",
            "the version 4.1.2.0 runs",
            "2026-12-15T23:10:23.078995Z INFO",
            "at 13:46:13 the frame",
            "clancy_gpu::host: device",
            "rax 0x7ff8a0 rbx ::",
            "256.1.1.1 and 1.2.3",
            "::1 and ::",
            "aa:bb:cc:dd:ee:ff",
            "0x4f3fc13 +0x23cf683",
        ] {
            assert_eq!(r.text(text), text, "{text}");
        }
    }

    #[test]
    fn a_whole_log_line_loses_every_personal_part() {
        let r = alice();
        let line = r"2026-12-15T23:10:23Z WARN clancy: C:\Users\Alice\Desktop\Clancy\bin\clancy.exe on DESKTOP-7QK2M1 (alice@mail.com, 83.12.4.9)";
        assert_eq!(
            r.text(line),
            r"2026-12-15T23:10:23Z WARN clancy: %USERPROFILE%\Desktop\Clancy\bin\clancy.exe on <pc> (<email>, <ip>)"
        );
    }

    #[test]
    fn names_in_a_binary_file_are_overwritten_in_place() {
        let utf16 = |t: &str| t.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let mut bytes = vec![0u8, 1];
        bytes.extend(utf16(r"C:\Users\Alice\Desktop\a.dll"));
        bytes.push(0);
        bytes.extend(b"host DESKTOP-7QK2M1 user ALICE end");
        bytes.extend(utf16("pc desktop-7qk2m1"));
        let len = bytes.len();
        alice().binary(&mut bytes);
        assert_eq!(bytes.len(), len);
        let mut want = vec![0u8, 1];
        want.extend(utf16(r"C:\Users\_____\Desktop\a.dll"));
        want.push(0);
        want.extend(b"host ______________ user _____ end");
        want.extend(utf16("pc ______________"));
        assert_eq!(bytes, want);
        // A longer word that starts alike stays.
        let mut other = b"Alicea".to_vec();
        alice().binary(&mut other);
        assert_eq!(other, b"Alicea");
    }
}
