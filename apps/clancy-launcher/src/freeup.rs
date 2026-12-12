//! Tools page, "Free up the PC": programs known to take memory and processor time while the
//! game runs (browsers, chat, other game launchers, recorders, cloud sync), listed with the
//! memory they use, for the player to close the ones they tick before playing.
//!
//! Only the programs of [`KNOWN`] are listed, never a process of Windows, of a driver or of an
//! antivirus, and never the game. Closing asks a program to close as its window's X would
//! (`taskkill` without `/F`): one with unsaved work can ask first, and one that only answers a
//! forced stop is left running and named. Nothing is closed without the player's tick.

use std::os::windows::process::CommandExt;

use anyhow::{Context, Result};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The programs offered, by their executable's name (lower case), with the name shown.
const KNOWN: &[(&str, &str)] = &[
    ("chrome.exe", "Google Chrome"),
    ("msedge.exe", "Microsoft Edge"),
    ("firefox.exe", "Firefox"),
    ("opera.exe", "Opera"),
    ("brave.exe", "Brave"),
    ("vivaldi.exe", "Vivaldi"),
    ("discord.exe", "Discord"),
    ("spotify.exe", "Spotify"),
    ("steam.exe", "Steam"),
    ("steamwebhelper.exe", "Steam"),
    ("epicgameslauncher.exe", "Epic Games Launcher"),
    ("epicwebhelper.exe", "Epic Games Launcher"),
    ("battle.net.exe", "Battle.net"),
    ("eadesktop.exe", "EA app"),
    ("upc.exe", "Ubisoft Connect"),
    ("galaxyclient.exe", "GOG Galaxy"),
    ("riotclientservices.exe", "Riot Client"),
    ("onedrive.exe", "OneDrive"),
    ("ms-teams.exe", "Microsoft Teams"),
    ("teams.exe", "Microsoft Teams"),
    ("slack.exe", "Slack"),
    ("zoom.exe", "Zoom"),
    ("whatsapp.exe", "WhatsApp"),
    ("telegram.exe", "Telegram"),
    ("obs64.exe", "OBS Studio"),
    ("dropbox.exe", "Dropbox"),
    ("googledrivefs.exe", "Google Drive"),
    ("wallpaper32.exe", "Wallpaper Engine"),
    ("wallpaper64.exe", "Wallpaper Engine"),
];

/// A program open now: the name shown, its processes and the memory they use together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    pub pids: Vec<u32>,
    pub mem_mb: u64,
}

/// One line of `tasklist /fo csv /nh`: executable, process id, session number, memory in KB.
fn parse_line(line: &str) -> Option<(String, u32, u32, u64)> {
    let fields: Vec<&str> = line.trim().strip_prefix('"')?.strip_suffix('"')?.split("\",\"").collect();
    if fields.len() < 5 {
        return None;
    }
    let pid = fields[1].parse().ok()?;
    let session = fields[3].parse().ok()?;
    // "123.456 K", "123,456 K", "123 456 K": the digits, whatever the separator.
    let kb = fields[4].chars().filter(char::is_ascii_digit).collect::<String>().parse().ok()?;
    Some((fields[0].to_ascii_lowercase(), pid, session, kb))
}

/// The known programs in `tasklist`'s output, the largest first. Session 0's processes (services)
/// are left out: a program's service is not the program.
fn programs_in(text: &str) -> Vec<Program> {
    let mut out: Vec<Program> = Vec::new();
    for (exe, pid, session, kb) in text.lines().filter_map(parse_line) {
        if session == 0 {
            continue;
        }
        let Some(&(_, name)) = KNOWN.iter().find(|(e, _)| *e == exe) else { continue };
        match out.iter_mut().find(|p| p.name == name) {
            Some(p) => {
                p.pids.push(pid);
                p.mem_mb += kb / 1024;
            }
            None => out.push(Program { name: name.to_owned(), pids: vec![pid], mem_mb: kb / 1024 }),
        }
    }
    out.sort_by(|a, b| b.mem_mb.cmp(&a.mem_mb).then_with(|| a.name.cmp(&b.name)));
    out
}

/// The known programs open now.
pub fn scan() -> Result<Vec<Program>> {
    let out = std::process::Command::new("tasklist").args(["/fo", "csv", "/nh"]).creation_flags(CREATE_NO_WINDOW).output().context("running tasklist")?;
    Ok(programs_in(&String::from_utf8_lossy(&out.stdout)))
}

/// Asks `program` to close, as its window's X would. Whether Windows took the request: a
/// program that answers only a forced stop says no, and is left running.
pub fn close(program: &Program) -> bool {
    let mut cmd = std::process::Command::new("taskkill");
    for pid in &program.pids {
        cmd.arg("/PID").arg(pid.to_string());
    }
    cmd.creation_flags(CREATE_NO_WINDOW).output().is_ok_and(|o| o.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasklist_lines_are_read_whatever_the_thousands_separator() {
        assert_eq!(parse_line("\"chrome.exe\",\"1234\",\"Console\",\"1\",\"245.760 K\""), Some(("chrome.exe".into(), 1234, 1, 245_760)));
        assert_eq!(parse_line("\"Discord.exe\",\"88\",\"Console\",\"1\",\"102,400 K\""), Some(("discord.exe".into(), 88, 1, 102_400)));
        assert_eq!(parse_line("\"x.exe\",\"8\",\"Console\",\"1\",\"1\u{a0}024 K\""), Some(("x.exe".into(), 8, 1, 1024)));
        assert_eq!(parse_line("INFO: No tasks are running"), None);
    }

    #[test]
    fn only_known_programs_are_offered_grouped_and_largest_first() {
        let text = "\"System\",\"4\",\"Services\",\"0\",\"144 K\"\r\n\
                    \"chrome.exe\",\"10\",\"Console\",\"1\",\"204,800 K\"\r\n\
                    \"chrome.exe\",\"11\",\"Console\",\"1\",\"102,400 K\"\r\n\
                    \"Discord.exe\",\"20\",\"Console\",\"1\",\"409,600 K\"\r\n\
                    \"svchost.exe\",\"30\",\"Console\",\"1\",\"999,999 K\"\r\n\
                    \"steam.exe\",\"40\",\"Console\",\"1\",\"51,200 K\"\r\n\
                    \"steamwebhelper.exe\",\"41\",\"Console\",\"1\",\"51,200 K\"\r\n\
                    \"OneDrive.exe\",\"50\",\"Services\",\"0\",\"51,200 K\"\r\n\
                    \"clancy.exe\",\"60\",\"Console\",\"1\",\"9,999,999 K\"\r\n";
        let p = programs_in(text);
        assert_eq!(p.iter().map(|p| (p.name.as_str(), p.mem_mb)).collect::<Vec<_>>(), [("Discord", 400), ("Google Chrome", 300), ("Steam", 100)]);
        assert_eq!(p[1].pids, [10, 11]);
    }
}
