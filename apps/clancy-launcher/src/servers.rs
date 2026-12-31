//! The public servers of AmericasM (<https://americasm.tech>), a multiplayer program apart from
//! Clancy: their list, read only while the Servers page is shown, whether AmericasM is on this PC,
//! and the link that opens one of the servers in it. The launcher neither carries nor downloads it.
//!
//! What a server says of itself is written by whoever runs it: it is shown as short plain text, and
//! only an id of the exact shape goes into the link.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::json::{self, Value};

/// Where the list is published (asked with nothing about the player or the PC).
pub const LIST_URL: &str = "https://americasm.tech/v1/directory";
/// AmericasM's own page, opened in the browser.
pub const DOWNLOAD_URL: &str = "https://americasm.tech/download";
/// The most servers kept.
const SERVERS_MOST: usize = 500;
/// The most characters of a server's name, description and tag, and the most tags.
const NAME_CHARS: usize = 80;
const ABOUT_CHARS: usize = 200;
const TAG_CHARS: usize = 24;
const TAGS_MOST: usize = 6;

/// A server of the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub about: String,
    pub tags: Vec<String>,
    pub players: u32,
    /// Its places (0: not said).
    pub places: u32,
    /// Only the players its owner let in may join.
    pub whitelist: bool,
}

impl Server {
    pub fn full(&self) -> bool {
        self.places > 0 && self.players >= self.places
    }
}

/// Why there is no new list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The site was not reached.
    Offline,
    /// It answered with an error, or with something that is not the list.
    Answer,
}

/// `cta:` and 32 lowercase hexadecimal digits.
fn is_id(id: &str) -> bool {
    id.strip_prefix("cta:").is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// `text` as one line of at most `most` characters (an ellipsis marks a cut), with no control
/// character nor one that turns the direction of the text.
fn tidy(text: &str, most: usize) -> String {
    let plain: String = text
        .chars()
        .map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .filter(|c| !matches!(c, '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        .collect();
    let line = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let cut: String = line.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// The servers of the published list, those with more players first. One that is not well formed is
/// left out; `None` where the answer is no list at all.
pub fn read(answer: &str) -> Option<Vec<Server>> {
    let Value::List(all) = json::parse(answer)? else { return None };
    let mut seen = HashSet::new();
    let mut servers: Vec<Server> = all
        .iter()
        .filter_map(|s| {
            let id = s.get("server_id").text().filter(|id| is_id(id))?;
            let name = tidy(s.get("name").text()?, NAME_CHARS);
            if name.is_empty() || !seen.insert(id) {
                return None;
            }
            // A number that cannot be a count (negative, absurd) is none.
            let count = |key: &str| s.get(key).number().filter(|n| (0.0..=100_000.0).contains(n)).map_or(0, |n| n as u32);
            Some(Server {
                id: id.to_owned(),
                name,
                about: tidy(s.get("description").text().unwrap_or(""), ABOUT_CHARS),
                tags: s.get("tags").list().iter().filter_map(Value::text).map(|t| tidy(t, TAG_CHARS)).filter(|t| !t.is_empty()).take(TAGS_MOST).collect(),
                players: count("players"),
                places: count("max_players"),
                whitelist: *s.get("whitelisted") == Value::Bool(true),
            })
        })
        .take(SERVERS_MOST)
        .collect();
    servers.sort_by_key(|s| std::cmp::Reverse(s.players));
    Some(servers)
}

/// The published list.
pub fn fetch() -> Result<Vec<Server>, Failure> {
    let answer = clancy_net::text(LIST_URL).map_err(|e| if clancy_net::unreachable(&e) { Failure::Offline } else { Failure::Answer })?;
    read(&answer).ok_or(Failure::Answer)
}

/// The link that opens the server `id` in AmericasM; none for an id of another shape.
pub fn link(id: &str) -> Option<String> {
    is_id(id).then(|| format!("americasm://connect/{id}"))
}

/// The program in the command Windows keeps for a kind of link (`"C:\...\AmericasM.exe" --connect-uri "%1"`).
fn program_of(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split_once('"')?.0,
        None => command.split_whitespace().next()?,
    };
    (!program.is_empty()).then(|| PathBuf::from(program))
}

/// Whether AmericasM is on this PC: Windows has a program for its links, and it is still there.
pub fn installed() -> bool {
    link_command().as_deref().and_then(program_of).is_some_and(|p| p.is_file())
}

/// The command Windows runs for an `americasm://` link.
fn link_command() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
    let key: Vec<u16> = r"americasm\shell\open\command".encode_utf16().chain(Some(0)).collect();
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: a terminated string, the key's default value (no name), a buffer and its length in bytes.
    let r = unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key.as_ptr(), std::ptr::null(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    if r != 0 {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> String {
        format!("cta:{n:032x}")
    }

    #[test]
    fn the_list_is_read_with_the_fullest_first() {
        let list = format!(
            r#"[{{"server_id": "{}", "name": "Empty", "players": 0, "max_players": 64, "tags": ["rp"], "server_version": "6.4.2"}},
                {{"server_id": "{}", "name": "Busy", "description": "Serious RP", "players": 6, "max_players": 6, "tags": ["rp", 7, "", "eu"], "whitelisted": true}}]"#,
            id(1),
            id(2)
        );
        let servers = read(&list).unwrap();
        assert_eq!(servers[0], Server { id: id(2), name: "Busy".into(), about: "Serious RP".into(), tags: vec!["rp".into(), "eu".into()], players: 6, places: 6, whitelist: true });
        assert!(servers[0].full() && !servers[1].full());
        assert_eq!(servers[1].name, "Empty");
        assert_eq!(read("[]"), Some(Vec::new()));
    }

    #[test]
    fn a_server_not_well_formed_is_left_out_alone() {
        let list = format!(
            r#"[null, "text", {{}}, {{"server_id": "cta:../../x", "name": "Path"}}, {{"server_id": "{one}"}}, {{"server_id": "{two}", "name": " \u202e\n"}},
                {{"server_id": "{three}", "name": "Kept", "players": -4, "max_players": "64", "tags": "rp", "description": 7, "whitelisted": "yes"}},
                {{"server_id": "{three}", "name": "Again"}}]"#,
            one = id(1),
            two = id(2),
            three = id(3)
        );
        let servers = read(&list).unwrap();
        assert_eq!(servers, [Server { id: id(3), name: "Kept".into(), ..Server::default() }]);
        // Places not said: not full.
        assert!(!servers[0].full());
        for answer in ["", r#"{"error": 1}"#, "<html>", "7"] {
            assert_eq!(read(answer), None, "{answer}");
        }
        let many: Vec<String> = (1..=600).map(|n| format!(r#"{{"server_id": "{}", "name": "S"}}"#, id(n))).collect();
        assert_eq!(read(&format!("[{}]", many.join(","))).unwrap().len(), SERVERS_MOST);
    }

    #[test]
    fn a_servers_words_are_one_short_plain_line() {
        assert_eq!(tidy("a\u{0}b\r\n\t c\u{202e}d\u{200b}", 80), "a b cd");
        assert_eq!(tidy("ab cd", 4), "ab…");
        assert_eq!(tidy(&"n".repeat(100), NAME_CHARS).chars().count(), NAME_CHARS);
    }

    #[test]
    fn only_a_whole_id_goes_into_the_link() {
        assert_eq!(link(&id(10)), Some(format!("americasm://connect/{}", id(10))));
        for bad in [String::new(), "cta:1".into(), id(10).to_uppercase(), format!("{} ", id(1)), format!("{}&x=1", id(1)), format!("{}\" --x", id(1)), "cta:٠٠٠٠٠٠٠٠٠٠٠٠٠٠٠٠".into()] {
            assert_eq!(link(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_program_is_taken_from_windows_command() {
        assert_eq!(program_of(r#""C:\A b\AmericasM.exe" --connect-uri "%1""#), Some(PathBuf::from(r"C:\A b\AmericasM.exe")));
        assert_eq!(program_of(r"C:\AmericasM.exe %1"), Some(PathBuf::from(r"C:\AmericasM.exe")));
        for bad in ["", "  ", "\"", "\"\" %1"] {
            assert_eq!(program_of(bad), None, "{bad}");
        }
    }
}
