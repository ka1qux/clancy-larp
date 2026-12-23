//! What the installed `clancy.exe` says it can do (`clancy.exe capabilities`): a line `<name>\t<version>`
//! for each feature. A feature that is not named there is not used, so a `clancy.exe` that has not
//! the command (or answers with anything else) leaves the launcher as it was before it.

use crate::paths::Layer;

/// The keys of the layer's own `controls.ini`, edited through `clancy.exe` ([`crate::controls`]).
pub const CONTROLS: &str = "controls";
/// The list of control styles (the button icons) that `settings-catalog` gives with their words.
pub const PROMPTS: &str = "prompts";
/// The settings catalogue's `cost` lines: what each option costs, shown beside its row.
pub const COST: &str = "cost";
/// The cores shaders are compiled on (`CLANCY_SHADER_THREADS`).
pub const SHADER_THREADS: &str = "shader_threads";
/// The DLSS INT8 package's loading (`CLANCY_DLSS_INT8`, experimental): the Mods page offers it only
/// where `clancy.exe` has it ([`crate::dlssint8`]).
pub const DLSS_INT8: &str = "dlss_int8";
/// The preparation of the shaders says its progress (`logs\prepare-progress.txt`), what the cache
/// lacks (`preload-status`) and stops when asked (`logs\prepare-stop`): [`crate::preload`].
pub const PRELOAD_PROGRESS: &str = "preload_progress";

/// A story save of a PlayStation 5 or an Xbox brought into the game's (`save-import`):
/// [`crate::saveimport`].
pub const SAVE_IMPORT: &str = "save_import";

/// Intel XeSS as the upscaler (`upscaler = xess`, experimental, any card), from `libxess.dll` in
/// `CLANCY_XESS_PATH`.
pub const XESS_SR: &str = "xess_sr";
/// Intel XeSS frame generation at 3x and 4x on any card (`CLANCY_XESS_FG_UNLOCK`); without it, 2x.
pub const XESS_MFG: &str = "xess_mfg";
/// `clancy.exe benchmark` (the Performance page's run, its result and code to share); version 2:
/// `--scene`, the default scene ([`crate::bench`]).
pub const BENCHMARK: &str = "benchmark";
/// `clancy.exe autoconfig`: a proposal of options for a target frame rate, from a benchmark's result.
pub const AUTOCONFIG: &str = "autoconfig";

/// VISE started from `mods\vise\` (its `vise_core.dll`, no proxy): the catalogue offers it and the
/// mods of the curated list that run on it ([`crate::modstore`]).
pub const VISE: &str = "vise";

/// The features of a `clancy.exe` and the version of each.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    features: Vec<(String, u32)>,
}

impl Caps {
    /// `clancy.exe capabilities`'s text: its lines of a name and a version, any other line passed
    /// over (the D3D12 runtime's notes, an older `clancy.exe`'s complaint). A feature named twice has
    /// its newest version.
    pub fn parse(text: &str) -> Caps {
        let mut features: Vec<(String, u32)> = Vec::new();
        for line in text.trim_start_matches('\u{feff}').lines().take(200) {
            let mut fields = line.trim_end_matches('\r').split('\t');
            let (Some(name), Some(version)) = (fields.next(), fields.next()) else { continue };
            let name = name.trim();
            let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            let Ok(version) = version.trim().parse::<u32>() else { continue };
            if !named {
                continue;
            }
            match features.iter_mut().find(|(n, _)| n == name) {
                Some(slot) => slot.1 = slot.1.max(version),
                None => features.push((name.to_owned(), version)),
            }
        }
        Caps { features }
    }

    /// The version of `name`, where `clancy.exe` has it.
    pub fn version(&self, name: &str) -> Option<u32> {
        self.features.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    /// Whether `clancy.exe` has `name` at version `min` or newer.
    pub fn has(&self, name: &str, min: u32) -> bool {
        self.version(name).is_some_and(|v| v >= min)
    }

    /// Whether `clancy.exe` said nothing recognisable.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.features.is_empty()
    }
}

/// What `layer`'s `clancy.exe` can do: none of it where it answers without the command (an older
/// one, which fails on it); `Err` where it did not answer at all (not started, or ended after the
/// deadline: [`crate::controls::TIMEOUT`]), which is no word on what it can do. Runs the program,
/// in the game's environment (`env`): not for the window's thread.
pub fn load(layer: &Layer, env: &[(String, String)]) -> Result<Caps, String> {
    Ok(answer(crate::controls::exec(layer, env, &[std::ffi::OsString::from("capabilities")])?))
}

/// What an answer of `clancy.exe capabilities` (its exit and its output) says it can do.
fn answer((ok, out, _): (bool, String, String)) -> Caps {
    if ok { Caps::parse(&out) } else { Caps::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_features_and_their_versions_are_read() {
        // As this version of `clancy.exe` prints them.
        let caps = Caps::parse("shader_threads\t1\ndlss_int8\t1\nprompts\t1\ncontrols\t1\n");
        assert!(caps.has(CONTROLS, 1) && caps.has(PROMPTS, 1) && caps.has(SHADER_THREADS, 1) && caps.has(DLSS_INT8, 1));
        assert_eq!(caps.version(CONTROLS), Some(1));
        // A newer version has the older one's features; an older one does not have the newer's.
        let newer = Caps::parse("controls\t2\r\nprompts\t0\r\n");
        assert!(newer.has(CONTROLS, 1) && newer.has(CONTROLS, 2) && !newer.has(CONTROLS, 3));
        assert!(!newer.has(PROMPTS, 1), "version 0 is not version 1");
        assert!(!newer.has(SHADER_THREADS, 1), "not named: not there");
    }

    #[test]
    fn nothing_recognisable_is_no_feature() {
        // Nothing, or what an older `clancy.exe` says of a command it does not have.
        for text in ["", "\n\n", "error: unrecognized subcommand 'capabilities'\n", "Usage: clancy [OPTIONS] <COMMAND>\n", "controls\n", "controls\tone\n", "\t1\n", "Controls\t1\n", "con trols\t1\n"] {
            let caps = Caps::parse(text);
            assert!(caps.is_empty(), "{text:?}");
            assert!(!caps.has(CONTROLS, 1));
        }
        assert_eq!(Caps::default(), Caps::parse(""));
    }

    #[test]
    fn other_lines_are_passed_over_and_the_newest_version_of_a_feature_stays() {
        let text = "D3D12 runtime: asking Windows for SDK version 616\ncontrols\t1\nsome note\nprompts\t1\textra\ncontrols\t3\ncontrols\t2\n";
        let caps = Caps::parse(text);
        assert_eq!(caps.version(CONTROLS), Some(3));
        assert_eq!(caps.version(PROMPTS), Some(1));
        assert_eq!(caps.version("D3D12 runtime: asking Windows for SDK version 616"), None);
        // A byte order mark before the first line.
        assert!(Caps::parse("\u{feff}controls\t1\n").has(CONTROLS, 1));
    }

    /// An answer is what it says (an older clancy.exe's failure on the command: no feature); no
    /// answer is not this, but an error of [`load`]'s.
    #[test]
    fn a_failed_command_is_no_feature() {
        assert!(answer((true, "controls\t1\n".into(), String::new())).has(CONTROLS, 1));
        assert!(answer((false, "controls\t1\n".into(), "error: unrecognized subcommand 'capabilities'".into())).is_empty());
    }

    /// The preparation's progress, as `clancy.exe` says it gives it; an older one does not.
    #[test]
    fn the_preparations_progress_is_a_feature_of_its_own() {
        assert!(Caps::parse("controls\t1\npreload_progress\t1\n").has(PRELOAD_PROGRESS, 1));
        assert!(!Caps::parse("controls\t1\ncost\t1\n").has(PRELOAD_PROGRESS, 1));
    }

    /// The costs, as this version of `clancy.exe` says it gives them; an older one does not.
    #[test]
    fn the_costs_are_a_feature_of_their_own() {
        assert!(Caps::parse("shader_threads\t1\ndlss_int8\t1\nprompts\t1\ncontrols\t1\ncost\t1\n").has(COST, 1));
        assert!(!Caps::parse("shader_threads\t1\ndlss_int8\t1\nprompts\t1\ncontrols\t1\n").has(COST, 1));
    }
}
