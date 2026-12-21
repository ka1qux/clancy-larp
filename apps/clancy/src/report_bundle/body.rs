//! The issue a report fills in: its title and its body in markdown, cut to
//! fit the address of a new issue (GitHub refuses one of about 8 KB).

/// The most bytes of `title=...&body=...`, percent-encoded, in the address
/// of a new issue: 8,000 less room for the repository's address before it.
pub(crate) const QUERY_MOST: usize = 7_800;
/// The most lines of the body.
pub(crate) const BODY_LINES: usize = 60;
/// The most characters of the title.
pub(crate) const TITLE_MOST: usize = 120;

/// What a body says, its parts apart so that it can be cut to fit.
#[derive(Clone, Debug, Default)]
pub(crate) struct Report {
    /// `**Key** value` lines: Clancy, the game, the card, the system, when.
    pub facts: Vec<(String, String)>,
    /// The crash's place, as `+0x4f3fc13` or `module+0x...`, if any.
    pub address: Option<String>,
    /// What is known of it ([`super::known::note`]).
    pub known: Option<String>,
    /// The crash entry's lines ([`super::public::entry`]).
    pub entry: Vec<String>,
    /// The log's last warnings and errors ([`super::public::log`]).
    pub log: Vec<String>,
    /// The zip's file name, which the player attaches.
    pub zip_name: String,
    /// What is not in the zip and why (`play.log is of a later run`).
    pub missing: Vec<String>,
    /// Whether the crash dump is in the zip.
    pub dump: bool,
}

/// What the player must know before the zip leaves the PC; `dump`: it has
/// the crash dump.
pub(crate) fn notice(dump: bool) -> String {
    let mut text = "The issue is public. What was recognised as personal (names, folders, addresses) was taken out of the zip, \
        but not everything can be recognised: open it and look before you attach it."
        .to_owned();
    if dump {
        text.push_str(
            " It has the crash dump: the stacks of every thread of the game's process (other programs' overlays and mods in it \
             too) and the paths of the loaded modules. It can hold pieces of text from memory that nobody can check by eye.",
        );
    }
    text
}

/// `text` percent-encoded (unreserved characters kept).
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `text` without the three backticks that would close a code block.
fn in_code(text: &str) -> String {
    text.replace("```", "'''")
}

/// The issue's title: the build, then the crash's place or line.
pub(crate) fn title(build: Option<&str>, what: Option<&str>, address: Option<&str>, code: Option<&str>) -> String {
    let build = build.unwrap_or("(build unknown)");
    let text = match (what, address) {
        (None, _) => format!("Report {build}: the game ended without a crash entry"),
        (Some(_), Some(address)) => match code {
            Some(code) => format!("Crash {build}: {code} at {address}"),
            None => format!("Crash {build} at {address}"),
        },
        (Some(what), None) => format!("Crash {build}: {what}"),
    };
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    super::crashlog::cut(&text, TITLE_MOST).replace(" [...]", "...")
}

/// The body with at most `entry` lines of the crash entry and `log` of the
/// log's.
fn body_with(r: &Report, entry: usize, log: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for (key, value) in &r.facts {
        lines.push(format!("**{key}** {value}  "));
    }
    if let Some(address) = &r.address {
        lines.push(format!("**Address** `{address}`  "));
    }
    if let Some(known) = &r.known {
        lines.push(String::new());
        lines.push(format!("> {known}"));
    }
    if entry > 0 && !r.entry.is_empty() {
        lines.push(String::new());
        lines.push("Crash entry:".into());
        lines.push("```".into());
        lines.extend(r.entry.iter().take(entry).map(|l| in_code(l)));
        lines.push("```".into());
    }
    if log > 0 && !r.log.is_empty() {
        lines.push("Last warnings and errors of play.log:".into());
        lines.push("```".into());
        let skip = r.log.len().saturating_sub(log);
        lines.extend(r.log.iter().skip(skip).map(|l| in_code(l)));
        lines.push("```".into());
    }
    for missing in &r.missing {
        lines.push(format!("_{missing}_  "));
    }
    lines.push(String::new());
    lines.push("What was happening in the game: ".into());
    lines.push(String::new());
    lines.push(format!("(Attach {}: drag it into this box.)", r.zip_name));
    lines.push(String::new());
    lines.push(format!("> {}", notice(r.dump)));
    lines.push(String::new());
    lines.push("> Clancy never asks you to paste commands into PowerShell: a comment with `iex (irm ...)` or the like steals passwords, do not run it.".into());
    lines.join("\n") + "\n"
}

/// The body with every line of the entry and the log, for the zip's
/// `summary.md`.
pub(crate) fn full(r: &Report) -> String {
    body_with(r, usize::MAX, usize::MAX)
}

/// The body: every part, with as many of the entry's and the log's lines
/// as fit both [`BODY_LINES`] and, with `title`, [`QUERY_MOST`] once
/// percent-encoded; the log's lines go first, then the entry's.
pub(crate) fn body(r: &Report, title: &str) -> String {
    let fixed = body_with(r, 0, 0).lines().count();
    // The code blocks' own lines: a heading and two fences each, and a
    // blank line before the first.
    let room = BODY_LINES.saturating_sub(fixed + 7);
    let mut entry = r.entry.len().min(room.saturating_sub(r.log.len().min(room / 3)));
    let mut log = r.log.len().min(room - entry);
    loop {
        let text = body_with(r, entry, log);
        if query_len(title, &text) <= QUERY_MOST || (entry == 0 && log == 0) {
            return text;
        }
        if log > 0 {
            log -= 1;
        } else {
            entry -= 1;
        }
    }
}

fn query_len(title: &str, body: &str) -> usize {
    "title=".len() + escape(title).len() + "&body=".len() + escape(body).len()
}

/// The query of the address of a new issue: `title=...&body=...`, both
/// percent-encoded; the body cut at a line to fit [`QUERY_MOST`] if it
/// still does not.
pub(crate) fn query(title: &str, body: &str) -> String {
    let mut body = body.to_owned();
    while query_len(title, &body) > QUERY_MOST {
        let Some(end) = body.trim_end().rfind('\n') else {
            body.clear();
            break;
        };
        body.truncate(end + 1);
    }
    format!("title={}&body={}", escape(title), escape(&body))
}

/// A value as the command prints it after its key and a tab: one line, `\`
/// as `\\`, a line break as `\n`, a tab as `\t`.
pub(crate) fn one_line(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(entry: usize, log: usize) -> Report {
        Report {
            facts: vec![("Clancy".into(), "v1.11.0".into()), ("GPU".into(), "AMD Radeon RX 7600".into())],
            address: Some("+0x4f3fc13".into()),
            known: Some("Known crash (#1534): the pool. Fixed in 2.0: update Clancy.".into()),
            entry: (0..entry).map(|i| format!("  #{i} clancy-image-b99f876b74d4a77f.dll+0x4f3fc13 ```")).collect(),
            log: (0..log).map(|i| format!("23:10:{i:02} WARN clancy_gpu::host: a warning with some words {}", "x".repeat(60))).collect(),
            zip_name: "the zip `clancy-crash-1-2.zip`".into(),
            missing: vec!["play.log is of a later run: not in the zip".into()],
            dump: false,
        }
    }

    #[test]
    fn the_title_names_the_build_and_the_place() {
        assert_eq!(title(Some("v1.11.0"), Some("x"), Some("+0x4f3fc13"), Some("0xc0000005")), "Crash v1.11.0: 0xc0000005 at +0x4f3fc13");
        assert_eq!(title(Some("v1.9.7"), Some("host GPU failure:  device\nremoved"), None, None), "Crash v1.9.7: host GPU failure: device removed");
        assert_eq!(title(None, None, None, None), "Report (build unknown): the game ended without a crash entry");
        let long = title(Some("v1"), Some(&"w ".repeat(200)), None, None);
        assert!(long.chars().count() <= TITLE_MOST + 3 && long.ends_with("..."), "{long}");
    }

    #[test]
    fn a_short_report_is_whole() {
        let r = report(5, 3);
        let t = title(Some("v1.11.0"), Some("x"), r.address.as_deref(), None);
        let b = body(&r, &t);
        assert!(b.starts_with("**Clancy** v1.11.0  \n**GPU** AMD Radeon RX 7600  \n**Address** `+0x4f3fc13`  \n\n> Known crash"), "{b}");
        assert_eq!(b.matches("clancy-image").count(), 5);
        assert_eq!(b.matches("WARN").count(), 3);
        assert!(!b.contains("``` "), "a fence inside a line is broken: {b}");
        assert!(b.contains("_play.log is of a later run: not in the zip_"));
        assert!(b.contains("(Attach the zip `clancy-crash-1-2.zip`"));
        // It tells the truth of what the zip can hold.
        assert!(b.contains("not everything can be recognised") && !b.contains("stacks of every thread"));
        let with = body(&Report { dump: true, ..r }, &t);
        assert!(with.contains("stacks of every thread") && with.contains("text from memory"), "{with}");
    }

    #[test]
    fn a_long_report_fits_sixty_lines_and_the_address() {
        let r = report(40, 40);
        let t = title(Some("v1.11.0"), Some("x"), r.address.as_deref(), None);
        let b = body(&r, &t);
        assert!(b.lines().count() <= BODY_LINES, "{} lines", b.lines().count());
        assert!(b.matches("clancy-image").count() > b.matches("WARN").count(), "the entry before the log");
        assert!(b.matches("WARN").count() >= 1);
        let q = query(&t, &b);
        assert!(q.len() <= QUERY_MOST, "{}", q.len());
        assert!(q.starts_with("title=Crash%20v1.11.0%20at%20%2B0x4f3fc13&body=%2A%2AClancy%2A%2A"), "{q}");
    }

    #[test]
    fn wide_lines_are_dropped_to_fit_the_address() {
        let mut r = report(30, 30);
        for l in r.entry.iter_mut().chain(r.log.iter_mut()) {
            *l = format!("{l} {}", "é".repeat(100));
        }
        let t = "t";
        let b = body(&r, t);
        assert!(query_len(t, &b) <= QUERY_MOST);
        assert!(b.contains("What was happening in the game"));
        // Even a body that cannot fit is cut at a line.
        let q = query(t, &"line ü\n".repeat(2000));
        assert!(q.len() <= QUERY_MOST && q.ends_with("%0A"), "{}", q.len());
    }

    #[test]
    fn a_value_is_printed_on_one_line() {
        assert_eq!(one_line("a\\b\r\nc\td"), "a\\\\b\\nc\\td");
    }
}
