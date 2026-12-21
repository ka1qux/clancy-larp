//! The entries of a `crashes.log` (`unix time <n>, process <pid>, build <name>`
//! and the report's lines under it), the one a report is about, and its
//! lines as a report quotes them.

/// How long before a crash a panic of the same process is named with it: a
/// thread of ours that panicked leaves the game going wrong, and what ends
/// it later only follows from it.
pub(crate) const PANIC_LEADS_S: i64 = 60;

/// The most frames of an entry a summary quotes.
const FRAMES_QUOTED: usize = 12;
/// The most characters of a line a summary quotes.
const LINE_QUOTED: usize = 300;

/// One entry of a crash log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// When, in Unix seconds.
    pub when: i64,
    /// The process that wrote it, where the entry says it.
    pub pid: Option<u32>,
    /// The build that wrote it (`v1.9.7`), where the entry says it (1.9.6 on).
    pub build: Option<String>,
    /// The report's lines, the first the crash's (`clancy: unhandled exception ...`).
    pub lines: Vec<String>,
}

impl Entry {
    /// The entry's id, as `--crash` takes it: `<unix time>-<process>`.
    pub(crate) fn id(&self) -> String {
        format!("{}-{}", self.when, self.pid.unwrap_or(0))
    }

    /// The crash's line (`clancy: ...`), or an empty one.
    pub(crate) fn head(&self) -> &str {
        self.lines.first().map_or("", |l| l.trim())
    }

    /// Whether the entry is Clancy's: its crash line starts with `clancy:`
    /// (another program may write a file of the same name).
    pub(crate) fn is_clancy(&self) -> bool {
        self.head().get(..7).is_some_and(|p| p.eq_ignore_ascii_case("clancy:"))
    }

    /// Whether it is a panic's (`clancy: panic on thread ...`).
    pub(crate) fn is_panic(&self) -> bool {
        self.is_clancy() && self.head()[7..].trim_start().starts_with("panic on thread")
    }

    /// The crash's line without `clancy: `.
    pub(crate) fn what(&self) -> &str {
        let head = self.head();
        if self.is_clancy() { head[7..].trim_start() } else { head }
    }
}

/// Every entry of a crash log's `text`, in the file's order.
pub(crate) fn entries(text: &str) -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("unix time ")
            && let Some(when) = rest.split(',').next().and_then(|n| n.trim().parse::<i64>().ok())
        {
            let field = |name: &str| {
                rest.split(',').skip(1).find_map(|f| f.trim().strip_prefix(name)).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
            };
            found.push(Entry {
                when,
                pid: field("process ").and_then(|p| p.parse().ok()),
                build: field("build "),
                lines: Vec::new(),
            });
        } else if let Some(entry) = found.last_mut()
            && !(entry.lines.is_empty() && line.trim().is_empty())
        {
            entry.lines.push(line.to_owned());
        }
    }
    for entry in &mut found {
        while entry.lines.last().is_some_and(|l| l.trim().is_empty()) {
            entry.lines.pop();
        }
    }
    found
}

/// The newest of Clancy's entries (by the time it says, then by its place
/// in the file); `None` if there is none.
pub(crate) fn newest(entries: &[Entry]) -> Option<&Entry> {
    entries.iter().enumerate().filter(|(_, e)| e.is_clancy()).max_by_key(|(i, e)| (e.when, *i)).map(|(_, e)| e)
}

/// The entry whose id is `id` (`<unix time>-<process>`, or the time alone).
pub(crate) fn by_id<'a>(entries: &'a [Entry], id: &str) -> Option<&'a Entry> {
    let id = id.trim();
    entries.iter().rev().find(|e| e.id() == id || e.when.to_string() == id)
}

/// The panic of the same process up to [`PANIC_LEADS_S`] before `crash`
/// (the newest), when `crash` is not one itself.
pub(crate) fn leading_panic<'a>(entries: &'a [Entry], crash: &Entry) -> Option<&'a Entry> {
    if crash.is_panic() || crash.pid.is_none() {
        return None;
    }
    entries
        .iter()
        .filter(|e| e.is_panic() && e.pid == crash.pid && (0..=PANIC_LEADS_S).contains(&(crash.when - e.when)))
        .max_by_key(|e| e.when)
}

/// Where a crash happened, as its line says it: the module and the offset
/// in it (`game_scarlett` image, `clancy.exe`...), or a bare address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// The module's file name (`clancy-image-b99f876b74d4a77f.dll`), or
    /// `None` for an address in no module.
    pub module: Option<String>,
    pub offset: usize,
}

/// The name the runtime gives its copy of the game's executable.
const GAME_IMAGE: &str = "clancy-image-";

impl Place {
    /// Whether it is in the game's executable.
    pub(crate) fn in_game(&self) -> bool {
        self.module.as_deref().is_some_and(|m| m.to_ascii_lowercase().starts_with(GAME_IMAGE))
    }

    /// The build of the game's executable it is in, as its copy's name says
    /// it (the first 16 hex digits of the original's hash).
    pub(crate) fn game_build(&self) -> Option<String> {
        let module = self.module.as_deref()?.to_ascii_lowercase();
        module.strip_prefix(GAME_IMAGE)?.strip_suffix(".dll").map(str::to_owned)
    }

    /// How a report writes it: `+0x4f3fc13` in the game (as the
    /// troubleshooting page has it), `module+0x...` elsewhere, `0x...` bare.
    pub(crate) fn short(&self) -> String {
        match &self.module {
            _ if self.in_game() => format!("+{:#x}", self.offset),
            Some(module) => format!("{module}+{:#x}", self.offset),
            None => format!("{:#x}", self.offset),
        }
    }
}

/// The place written as `module+0x...` or `0x...` at the start of `text`.
pub(crate) fn place_in(text: &str) -> Option<Place> {
    let token = text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';')).next()?;
    let hex = |h: &str| usize::from_str_radix(h, 16).ok();
    match token.rsplit_once("+0x") {
        Some((module, offset)) if !module.is_empty() => Some(Place { module: Some(module.to_owned()), offset: hex(offset)? }),
        _ => Some(Place { module: None, offset: hex(token.strip_prefix("0x")?)? }),
    }
}

/// Where the crash of `entry` happened: after ` at ` in its line, for an
/// exception (`clancy: unhandled exception 0xc0000005 at <place> ...`);
/// `None` for the rest (a GPU failure's `page fault at 0x...` is an address
/// of the card's memory, not of code).
pub(crate) fn place(entry: &Entry) -> Option<Place> {
    exception_code(entry)?;
    let what = entry.what();
    let (_, after) = what.split_once(" at ")?;
    place_in(after)
}

/// The place of the fault before a breakpoint, where the entry names one
/// (`the fault before it: clancy: first-chance exception ... at <place>`).
pub(crate) fn fault_before(entry: &Entry) -> Option<Place> {
    let line = entry.lines.iter().find_map(|l| l.trim().strip_prefix("the fault before it:"))?;
    place_in(line.split_once(" at ")?.1)
}

/// The exception code of an exception's line (`0xc0000005`).
pub(crate) fn exception_code(entry: &Entry) -> Option<u32> {
    let what = entry.what();
    let rest = what.strip_prefix("unhandled exception ").or_else(|| what.strip_prefix("first-chance exception "))?;
    u32::from_str_radix(rest.split_whitespace().next()?.strip_prefix("0x")?, 16).ok()
}

/// What a well-known exception code means, in a few words.
pub(crate) fn code_name(code: u32) -> Option<&'static str> {
    Some(match code {
        0xC000_0005 => "access violation",
        0xC000_001D => "illegal instruction",
        0xC000_0096 => "privileged instruction",
        0xC000_0094 => "integer divide by zero",
        0xC000_00FD => "stack overflow",
        0xC000_0006 => "in-page error (a read from the disk failed)",
        0x8000_0003 => "breakpoint (an assertion)",
        0xC000_0409 => "stack buffer overrun / fast fail",
        0xE06D_7363 => "C++ exception",
        _ => return None,
    })
}

/// Whether a report line is a register dump (`rax ...`, `r8 ...`, `rbx -> ...`),
/// which a summary leaves to the file.
fn is_register_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("rax ") || t.starts_with("r8 ") || t.split_once(" -> 0x").is_some_and(|(name, _)| name.len() <= 3 && name.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// `line` cut to [`LINE_QUOTED`] characters, said where cut.
pub(crate) fn cut(line: &str, most: usize) -> String {
    match line.char_indices().nth(most) {
        Some((at, _)) => format!("{} [...]", &line[..at]),
        None => line.to_owned(),
    }
}

/// The entry's lines as a summary quotes them: the crash's line and what
/// the report says of it, the first [`FRAMES_QUOTED`] frames, and none of
/// the register dumps; each line at most [`LINE_QUOTED`] characters.
pub(crate) fn summary_lines(entry: &Entry) -> Vec<String> {
    let mut frames = 0;
    let mut out = Vec::new();
    for line in &entry.lines {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || is_register_line(line) {
            continue;
        }
        if trimmed.starts_with('#') {
            frames += 1;
            if frames > FRAMES_QUOTED {
                continue;
            }
        }
        out.push(cut(line.trim_end(), LINE_QUOTED));
    }
    if frames > FRAMES_QUOTED {
        out.push(format!("  ... {} frames more in crash-entry.txt", frames - FRAMES_QUOTED));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "unix time 1797468910, process 7148
clancy: unhandled exception 0xc0000005 at 0x0 (execute 0x0: nothing mapped there)
  rax 0x0 rbx 0x5bb03fb40c
  r8 0x1b8fd891d40 r9 0x7ffdb14da340
  #0  0x0
  #1  libxell.dll+0xcf51
  rbx -> 0x5bb03fb3e8: 1 0 0 9b94ac0

unix time 1797521600, process 8028, build v1.9.7
clancy: panic on thread \"host\": panicked at crates/clancy-gpu/src/host.rs:12:5:
index out of bounds

unix time 1797521609, process 8028, build v1.9.7
clancy: unhandled exception 0xc0000005 at clancy-image-b99f876b74d4a77f.dll+0x4f3fc13 (write 0x10: nothing mapped there)
  known cause: something
  #0  clancy-image-b99f876b74d4a77f.dll+0x4f3fc13
  #1  clancy-image-b99f876b74d4a77f.dll+0x4f3f682
  #2  clancy.exe+0xc6e95
  title said: hello

unix time 1797521000, process 9, build v1.9.7
another program: its own line
";

    #[test]
    fn the_entries_are_read_with_their_fields() {
        let all = entries(LOG);
        assert_eq!(all.len(), 4);
        assert_eq!((all[0].when, all[0].pid, all[0].build.as_deref()), (1797468910, Some(7148), None));
        assert_eq!(all[2].build.as_deref(), Some("v1.9.7"));
        assert_eq!(all[2].id(), "1797521609-8028");
        assert_eq!(all[2].lines.len(), 6, "{:?}", all[2].lines);
        assert!(!all[3].is_clancy());
        assert!(all[1].is_panic() && !all[2].is_panic());
    }

    #[test]
    fn the_newest_of_clancy_is_chosen_and_its_panic_named() {
        let all = entries(LOG);
        let crash = newest(&all).unwrap();
        assert_eq!(crash.id(), "1797521609-8028");
        assert_eq!(leading_panic(&all, crash).map(Entry::id).as_deref(), Some("1797521600-8028"));
        assert_eq!(by_id(&all, "1797468910-7148").map(|e| e.when), Some(1797468910));
        assert_eq!(by_id(&all, "1797468910").map(|e| e.when), Some(1797468910));
        assert_eq!(by_id(&all, "1-2"), None);
        assert_eq!(newest(&entries("unix time 5, process 1\nother: x\n")), None);
    }

    #[test]
    fn the_place_of_a_crash_is_read() {
        let all = entries(LOG);
        let place = place(&all[2]).unwrap();
        assert!(place.in_game());
        assert_eq!(place.offset, 0x4f3fc13);
        assert_eq!(place.short(), "+0x4f3fc13");
        assert_eq!(place.game_build().as_deref(), Some("b99f876b74d4a77f"));
        assert_eq!(super::place(&all[0]).unwrap().short(), "0x0");
        assert_eq!(exception_code(&all[2]), Some(0xc000_0005));
        assert_eq!(code_name(0xc000_0005), Some("access violation"));
        assert_eq!(place_in("clancy.exe+0x556dac (read)").unwrap().short(), "clancy.exe+0x556dac");
        // A panic's line names a source file, not a place, and a GPU
        // failure's an address of the card's memory.
        assert_eq!(super::place(&all[1]), None);
        let gpu = entries("unix time 1, process 2\nclancy: host GPU failure: host GPU device removed; page fault at 0x9617ba000; more\n");
        assert_eq!(super::place(&gpu[0]), None);
    }

    #[test]
    fn the_fault_before_a_breakpoint_is_read() {
        let e = &entries(
            "unix time 1, process 2\nclancy: unhandled exception 0x80000003 at clancy-image-b99f876b74d4a77f.dll+0x22106e0\n  the fault before it: clancy: first-chance exception 0xc0000005 at clancy.exe+0x2d5913 (read 0x0: nothing)\n",
        )[0];
        assert_eq!(fault_before(e).unwrap().short(), "clancy.exe+0x2d5913");
        assert_eq!(exception_code(e), Some(0x8000_0003));
    }

    #[test]
    fn a_summary_leaves_the_registers_and_cuts_the_frames() {
        let all = entries(LOG);
        assert_eq!(summary_lines(&all[0]), ["clancy: unhandled exception 0xc0000005 at 0x0 (execute 0x0: nothing mapped there)", "  #0  0x0", "  #1  libxell.dll+0xcf51"]);
        let mut many = all[2].clone();
        for i in 0..20 {
            many.lines.push(format!("  #{i} x"));
        }
        let lines = summary_lines(&many);
        assert_eq!(lines.iter().filter(|l| l.trim_start().starts_with('#')).count(), FRAMES_QUOTED);
        assert_eq!(lines.last().unwrap(), "  ... 11 frames more in crash-entry.txt");
        assert_eq!(cut(&"é".repeat(5), 3), "ééé [...]");
    }
}
