//! The crashes already known by their place, with their issues and the
//! release that addressed them, so a report says it where the address is read.
//!
//! To add one: a line in [`KNOWN`]. The game's places are of build 1.0.2.1
//! (`Where::Game`); a place in our own code holds for the one build of
//! Clancy it was seen in (`Where::Ours`), since each build moves it.

use super::crashlog::Place;

/// The game build the [`Where::Game`] offsets are of (its copy's name).
pub(crate) const GAME_1_0_2_1: &str = "b99f876b74d4a77f";

/// Where a known crash happens.
pub(crate) enum Where {
    /// Offsets in the game's executable, build 1.0.2.1.
    Game(&'static [usize]),
    /// Offsets in a module of ours (`clancy.exe`), of one build (`v1.9.9`).
    Ours { module: &'static str, build: &'static str, offsets: &'static [usize] },
}

/// A known crash.
pub(crate) struct Known {
    pub place: Where,
    /// The issues that report it (`#1476, #1534`).
    pub issues: &'static str,
    /// What it is, in a sentence.
    pub what: &'static str,
    /// The release with a change meant to end it (`2.0`), if there is one:
    /// whether it did, the reports say.
    pub addressed_in: Option<&'static str>,
}

/// The known crashes. Newest knowledge first is not needed: a place is in
/// one line only (a test holds it).
pub(crate) const KNOWN: &[Known] = &[
    Known {
        place: Where::Game(&[0x4f3fc13]),
        issues: "#1476, #1534",
        what: "the game's pool of 48-byte graphics records ran empty in a busy scene and the game wrote a record at address 0",
        addressed_in: Some("2.0"),
    },
    Known {
        place: Where::Game(&[0x2215c35, 0x2215da9, 0x23cf683, 0x258b000, 0x29e0880, 0x390e0c0, 0x402ac70]),
        issues: "#1418, #1447, #1548",
        what: "the game stood still for 30 s and its own watchdog closed it: pipelines compiled while loading for the first time, or the graphics card stopped answering during play",
        addressed_in: None,
    },
    Known {
        place: Where::Game(&[0x3de5030]),
        issues: "#426, #1401, #1493, #1495, #1568",
        what: "a read through a null object in the game's script interpreter (a mission's script)",
        addressed_in: None,
    },
    Known {
        place: Where::Game(&[0x3de5cea]),
        issues: "#1287, #1429, #1565",
        what: "a script's call through a null object in the game's script interpreter",
        addressed_in: None,
    },
    Known {
        place: Where::Game(&[0x22106e0]),
        issues: "#1476, #1521",
        what: "the game's own crash handler; the fault before it, named in the crash entry, is the cause",
        addressed_in: None,
    },
    Known {
        place: Where::Game(&[0x4da6315]),
        issues: "#1557",
        what: "the game could not read its own data: the drive stopped answering, or a game file is damaged",
        addressed_in: None,
    },
    Known {
        place: Where::Game(&[0x1330a44, 0x1330a4a]),
        issues: "#2391",
        what: "the game's check of packed data it reads (a pack or a film) failed: a game file is damaged or was changed",
        addressed_in: None,
    },
    Known {
        place: Where::Ours { module: "clancy.exe", build: "v1.9.9", offsets: &[0x556dac] },
        issues: "#1547",
        what: "a read at 0x610 in Clancy's code, called by the game",
        addressed_in: None,
    },
];

/// The release part of a build's name (`v1.9.7-amd` gives 1, 9, 7).
fn release(build: &str) -> Vec<u32> {
    let build = build.trim().trim_start_matches(['v', 'V']);
    build
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()
        .unwrap_or("")
        .split('.')
        .map_while(|n| n.parse().ok())
        .collect()
}

/// Whether `build` is `release` or later (missing parts are 0).
fn at_least(build: &str, release_name: &str) -> Option<bool> {
    let (have, want) = (release(build), release(release_name));
    if have.is_empty() || want.is_empty() {
        return None;
    }
    let len = have.len().max(want.len());
    let pad = |v: &[u32]| (0..len).map(|i| v.get(i).copied().unwrap_or(0)).collect::<Vec<_>>();
    Some(pad(&have) >= pad(&want))
}

/// The known crash at `place`, for a crash of Clancy `build`.
pub(crate) fn find(place: &Place, build: Option<&str>) -> Option<&'static Known> {
    KNOWN.iter().find(|k| match &k.place {
        Where::Game(offsets) => place.game_build().as_deref() == Some(GAME_1_0_2_1) && offsets.contains(&place.offset),
        Where::Ours { module, build: of, offsets } => {
            place.module.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(module))
                && build.is_some_and(|b| b == *of || b.strip_prefix(of).is_some_and(|rest| rest.starts_with('-')))
                && offsets.contains(&place.offset)
        }
    })
}

/// What a report says of a known crash, for a crash of Clancy `build`.
pub(crate) fn note(known: &Known, build: Option<&str>) -> String {
    let head = format!("Known crash ({}): {}.", known.issues, known.what);
    match known.addressed_in {
        None => format!("{head} Not fixed yet; this report helps."),
        Some(release) => match build.and_then(|b| at_least(b, release)) {
            Some(false) => format!("{head} Addressed in {release}: please confirm with it."),
            Some(true) => format!("{head} Addressed in {release}, and this build still crashed there: this report matters."),
            None => format!("{head} Addressed in {release}, please confirm."),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(offset: usize) -> Place {
        Place { module: Some(format!("clancy-image-{GAME_1_0_2_1}.dll")), offset }
    }

    #[test]
    fn the_pool_crash_is_known_and_addressed_in_2_0() {
        let known = find(&game(0x4f3fc13), Some("v1.11.0")).expect("known");
        assert_eq!(known.issues, "#1476, #1534");
        let old = note(known, Some("v1.11.0-amd"));
        assert!(old.ends_with("Addressed in 2.0: please confirm with it."), "{old}");
        let new = note(known, Some("v2.0.1"));
        assert!(new.contains("this build still crashed there"), "{new}");
        assert!(note(known, None).ends_with("Addressed in 2.0, please confirm."));
    }

    #[test]
    fn a_place_is_known_only_in_its_build() {
        // Another game build, another module, an unknown offset.
        assert!(find(&Place { module: Some("clancy-image-0123456789abcdef.dll".into()), offset: 0x4f3fc13 }, None).is_none());
        assert!(find(&Place { module: Some("D3D12Core.dll".into()), offset: 0x4f3fc13 }, None).is_none());
        assert!(find(&game(0x4f3fc14), None).is_none());
        // The native engine's program is of that build.
        assert!(find(&Place { module: Some("clancy-game.exe".into()), offset: 0x4f3fc13 }, None).is_some());
        // Our own code: its build only.
        let ours = Place { module: Some("CLANCY.EXE".into()), offset: 0x556dac };
        assert!(find(&ours, Some("v1.9.9")).is_some());
        assert!(find(&ours, Some("v1.9.9-amd")).is_some());
        assert!(find(&ours, Some("v1.9.91")).is_none());
        assert!(find(&ours, Some("v1.10.0")).is_none());
        assert!(find(&ours, None).is_none());
    }

    #[test]
    fn releases_compare_by_their_numbers() {
        assert_eq!(at_least("v1.9.10", "1.9.9"), Some(true));
        assert_eq!(at_least("v1.11.0-amd", "2.0"), Some(false));
        assert_eq!(at_least("v2.0", "2.0.0"), Some(true));
        assert_eq!(at_least("dev", "2.0"), None);
    }

    #[test]
    fn each_place_is_in_one_line() {
        let mut seen = std::collections::HashSet::new();
        for k in KNOWN {
            let (module, offsets) = match &k.place {
                Where::Game(o) => ("game", *o),
                Where::Ours { module, offsets, .. } => (*module, *offsets),
            };
            assert!(!k.issues.is_empty() && !k.what.ends_with('.'), "{}", k.what);
            for o in offsets {
                assert!(seen.insert((module, *o)), "{module}+{o:#x} twice");
            }
        }
    }
}
