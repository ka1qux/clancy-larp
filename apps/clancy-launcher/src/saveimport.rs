//! A story save of a PlayStation 5 or an Xbox brought into the game's saves by `clancy.exe
//! save-import` ([`crate::caps::SAVE_IMPORT`]): the command, what it says (a line a record, its
//! fields parted by tabs) and its errors by code. The command does the work: it copies the saves of
//! now to `backups\import-<time>` first (outside the five of [`crate::play::backup_saves`]), takes a
//! free slot and never writes over a save. Looked at first (`--dry-run`), for the player's yes.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use crate::paths::Layer;

/// How long a look and an import may take: a zip may be of 512 MB, on a slow disk. An import is not
/// cut short lightly (it would leave a slot half written).
const LOOK: Duration = Duration::from_secs(120);
const BRING: Duration = Duration::from_secs(900);
/// The most kept of what it writes.
const MAX_OUTPUT: usize = 1 << 20;
/// The saves a question lists by name, and the longest name (it comes from the file).
pub const LISTED: usize = 8;
const NAME_CHARS: usize = 60;

/// A save the command found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The mission's name, as the save has it.
    pub name: String,
    /// The story's completion in hundredths of a percent, where the save says it.
    pub done: Option<u32>,
    pub ps5: bool,
}

/// What a look or an import said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub found: Vec<Found>,
    /// Entries passed over that may have been saves (a sealed one, a link).
    pub skipped: usize,
    /// The folder the saves of before were copied to (none: there were none, or only a look).
    pub backup: Option<String>,
    /// The game has an autosave, which its next one will write over.
    pub autosave: bool,
    /// The saves brought (a look: those that would be).
    pub count: usize,
}

/// Why it did not: the command's code (one of its own, or anything else) and its reason in English.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub code: String,
    pub reason: String,
}

impl Failed {
    /// The text that says it; `csave_e_other`, which takes the reason, for a code not known.
    pub fn text_key(&self) -> &'static str {
        match self.code.as_str() {
            "not_found" | "read" => "csave_e_read",
            "zip" => "csave_e_zip",
            "no_save" => "csave_e_none",
            "encrypted" => "csave_e_sealed",
            "bad_save" => "csave_e_bad",
            "no_free_slot" => "csave_e_full",
            "backup" => "csave_e_backup",
            _ => "csave_e_other",
        }
    }
}

/// `text` as one short line of plain words: a name out of a file.
fn plain(text: &str, most: usize) -> String {
    let line = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most { line } else { line.chars().take(most - 1).collect::<String>() + "\u{2026}" }
}

/// What the command wrote: its report, whole only with its last line (`done`), or its error. A line
/// not known is passed over.
pub fn parse(text: &str) -> Result<Report, Failed> {
    let mut r = Report::default();
    let mut done = None;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let fields: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        let at = |n: usize| fields.get(n).map_or("", |f| f.trim());
        match at(0) {
            "error" => return Err(Failed { code: at(1).to_owned(), reason: plain(at(2), 200) }),
            // found, the entry, its kind, the name, the completion.
            "found" => {
                let percent = at(4).parse::<f32>().ok().filter(|p| *p > 0.0 && *p <= 100.0);
                r.found.push(Found { name: plain(at(3), NAME_CHARS), done: percent.map(|p| (p * 100.0).round() as u32), ps5: at(2).starts_with("ps5") });
            }
            // An older version of a container, or one deleted: not a save the player misses.
            "skipped" => r.skipped += usize::from(!matches!(at(2), "unfinished version" | "deleted container")),
            "backup" => r.backup = Some(at(1).to_owned()).filter(|b| !b.is_empty() && b != "-"),
            "note" => r.autosave |= at(1) == "autosave",
            "done" => done = at(1).parse::<usize>().ok(),
            _ => {}
        }
    }
    match done {
        Some(count) if count > 0 => Ok(Report { count, ..r }),
        _ => Err(Failed { code: String::new(), reason: String::new() }),
    }
}

/// The command's line for the save (or the folder, or the zip) `from`; `look`: nothing written.
fn args(layer: &Layer, from: &Path, look: bool) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec!["save-import".into(), from.into(), "--data".into(), layer.data.clone().into(), "--backups".into(), layer.home.join("backups").into()];
    if look {
        a.push("--dry-run".into());
    }
    a
}

/// Runs it, in the helpers' environment `env`: what it wrote, for [`parse`]; `Err` where it could not
/// be started, did not end, or ended badly without a word of its own. Not for the window's thread.
pub fn run(layer: &Layer, env: &[(String, String)], from: &Path, look: bool) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new(&layer.exe);
    cmd.args(args(layer, from, look)).current_dir(&layer.home).creation_flags(0x0800_0000);
    crate::play::with_environment(&mut cmd, env);
    // A look ends with the launcher; an import never does (its close is held meanwhile).
    let out = if look { crate::paths::question_output_within(&mut cmd, LOOK, MAX_OUTPUT) } else { crate::paths::helper_output_within(&mut cmd, BRING, MAX_OUTPUT) };
    let out = out.map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() || said.lines().any(|l| l.starts_with("error\t")) {
        return Ok(said);
    }
    Err(plain(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or(""), 200))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_says_what_would_come() {
        let text = "dry_run\t1\r\nsource\tC:\\s.zip\r\nskipped\ta/v1.new\tunfinished version\r\nskipped\tb\tencrypted\r\n\
            found\tSARC0001\tps5_decrypted\tCompany Cars\t70.29\r\nfound\tx\txbox_encrypted\tA\u{7}B\t0.00\r\nbackup\t-\r\nnote\tautosave\tThe next\r\n\
            slot\tSARC0002\tC:\\d\r\nsomething\tnew\r\ndone\t2\r\n";
        let r = parse(text).unwrap();
        assert_eq!(r.found, [Found { name: "Company Cars".into(), done: Some(7029), ps5: true }, Found { name: "A B".into(), done: None, ps5: false }]);
        assert_eq!((r.skipped, r.backup, r.autosave, r.count), (1, None, true, 2));
    }

    #[test]
    fn an_import_names_its_backup() {
        let r = parse("found\ta\txbox_plain\tN\t12.5\nbackup\tC:\\Clancy\\backups\\import-20261221-120000\nslot\tSARC0000\tC:\\d\ndone\t1\n").unwrap();
        assert_eq!(r.backup.as_deref(), Some("C:\\Clancy\\backups\\import-20261221-120000"));
        assert!(!r.autosave && r.found[0].done == Some(1250));
    }

    #[test]
    fn each_error_has_its_words_and_a_cut_answer_is_one() {
        for (code, key) in [
            ("not_found", "csave_e_read"),
            ("read", "csave_e_read"),
            ("zip", "csave_e_zip"),
            ("no_save", "csave_e_none"),
            ("encrypted", "csave_e_sealed"),
            ("bad_save", "csave_e_bad"),
            ("no_free_slot", "csave_e_full"),
            ("config", "csave_e_other"),
            ("backup", "csave_e_backup"),
            ("write", "csave_e_other"),
            ("newer", "csave_e_other"),
        ] {
            let e = parse(&format!("source\tx\nerror\t{code}\tsome reason\n")).unwrap_err();
            assert_eq!((e.text_key(), e.reason.as_str()), (key, "some reason"), "{code}");
        }
        // Without its last line, or with no save in it, it did not end well.
        for text in ["", "found\ta\tps5_plain\tN\t1\nbackup\t-\n", "done\t0\n"] {
            assert_eq!(parse(text).unwrap_err().text_key(), "csave_e_other", "{text}");
        }
    }

    #[test]
    fn a_name_out_of_a_file_is_one_short_line() {
        assert_eq!(plain(" a\r\n b\u{0}c ", NAME_CHARS), "a b c");
        assert_eq!(plain(&"n".repeat(300), NAME_CHARS).chars().count(), NAME_CHARS);
    }

    #[test]
    fn a_look_writes_nothing_and_both_name_this_folder() {
        let dir = Path::new("C:\\Clancy");
        let layer = Layer { exe: dir.join("bin\\clancy.exe"), bin: dir.join("bin"), home: dir.into(), data: "D:\\saves".into(), replace: None };
        let words = |look| args(&layer, Path::new("C:\\my save.zip"), look).into_iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(words(true), ["save-import", "C:\\my save.zip", "--data", "D:\\saves", "--backups", "C:\\Clancy\\backups", "--dry-run"]);
        assert!(!words(false).contains(&"--dry-run".to_owned()));
    }
}
