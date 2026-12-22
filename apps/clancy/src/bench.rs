//! `clancy benchmark`: a short run of the game that ends by itself and leaves
//! a result to compare (`result`), and `clancy autoconfig`, the settings a
//! frame rate asks for from such a result (`autoconfig`).
//!
//! The run plays on a copy of the player's own data folder (their save and
//! settings, the title's folder without its `temp`) in a folder of its own,
//! so nothing the game writes, and nothing the end by force could tear,
//! reaches the player's saves; the shader and pipeline caches are the
//! player's. The scene is the one the save loads: the result is comparable
//! with another of the same place (its `place`, a hash of the save, and its
//! draws a frame) on the same PC. With a scene (`scene`, `--scene`), the copy
//! takes the scene's save in place of the player's saves, and results of any
//! PC with the same scene are of the same place (`place` is `scene-` and its
//! SHA-256's start). The weather fix is off in every run, so that the season
//! and the weather are the save's. A route of the virtual pad plays the start
//! and then turns the camera (`orbit`), walks (`walk`) or stays (`still`).
//! The world is on screen from the first frame of 500 draws; the warm-up
//! follows, then the measured stretch, then the game is ended.

pub(crate) mod autoconfig;
pub(crate) mod result;
pub(crate) mod stats;
#[cfg(windows)]
mod driver;
#[cfg(windows)]
pub(crate) mod scene;

#[cfg(windows)]
pub(crate) use driver::{Options, Refused, mark_game_running, run};

/// The routes, by name: the standard start (A every 3 s for 30 s from the
/// end of the pipeline hold, through the start screen into the save), then
/// what the pad does in the world.
pub(crate) const ROUTES: &[&str] = &["orbit", "walk", "still"];

/// The standard start of the measuring runs: the start screen waits for A
/// after the pipeline hold.
const START: &str = "h3 press A\nh6 press A\nh9 press A\nh12 press A\nh15 press A\n\
                     h18 press A\nh21 press A\nh24 press A\nh27 press A\nh30 press A\n";

/// The input script of route `name` (`CLANCY_INPUT_SCRIPT`'s format), for a
/// run of up to `seconds` after the hold; none for a name that is no route.
pub(crate) fn route_script(name: &str, seconds: u32) -> Option<String> {
    let mut script = format!("# clancy benchmark, route {name}\n{START}");
    match name {
        // The camera turning slowly right in place, as the aim runs turn it.
        "orbit" => script.push_str("h40 stick r 0.3 0\n"),
        // Forward with the camera turning, the direction changed every 20 s.
        "walk" => {
            script.push_str("h40 stick r 0.35 0\n");
            let turns = [(0.0, 1.0), (0.7, 0.7), (-0.7, 0.7), (0.0, 1.0)];
            let mut at = 40;
            let mut i = 0;
            while at <= seconds.max(40) {
                let (x, y) = turns[i % turns.len()];
                script.push_str(&format!("h{at} stick l {x} {y}\n"));
                at += 20;
                i += 1;
            }
        }
        "still" => {}
        _ => return None,
    }
    Some(script)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_route_starts_the_standard_way_and_reads_as_a_script() {
        for name in ROUTES {
            let script = route_script(name, 600).unwrap();
            assert!(script.contains("h3 press A\n") && script.contains("h30 press A\n"), "{name}");
            for line in script.lines().filter(|l| !l.starts_with('#')) {
                let mut words = line.split_whitespace();
                let when = words.next().unwrap();
                assert!(when.strip_prefix('h').is_some_and(|s| s.parse::<f64>().is_ok()), "{name}: {line}");
                assert!(matches!(words.next(), Some("press" | "stick")), "{name}: {line}");
            }
        }
        assert!(route_script("orbit", 60).unwrap().ends_with("h40 stick r 0.3 0\n"));
        assert!(!route_script("still", 60).unwrap().contains("stick"));
        let walk = route_script("walk", 120).unwrap();
        assert!(walk.contains("h40 stick l 0 1\nh60 stick l 0.7 0.7\nh80 stick l -0.7 0.7\nh100 stick l 0 1\nh120 stick l 0 1\n"), "{walk}");
        assert!(route_script("fly", 60).is_none());
    }
}
