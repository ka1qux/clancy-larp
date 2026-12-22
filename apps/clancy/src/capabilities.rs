//! `clancy capabilities`: what this executable can do, for the launcher. One
//! line per feature, `<feature>\t<version>`, in UTF-8; the launcher reads it
//! once when it opens and shows or hides each section by it.

use std::io::Write;

/// The features this build has, with the version of each one's contract with
/// the launcher (raise it when what the launcher may ask of a feature
/// changes; a feature removed is a line taken out).
///
/// To add one: append a line `("<feature>", <version>),` at the end of this
/// list, a lower-case ASCII name with `_` and no tab, and say what it means
/// in the README's "Commands for the launcher". Nothing else changes: the
/// command prints the list in this order.
pub(crate) const FEATURES: &[(&str, u32)] = &[
    // `CLANCY_SHADER_THREADS`: the most threads that prepare shaders and pipelines.
    ("shader_threads", 1),
    // `CLANCY_DLSS_INT8`: the DLSS INT8 package's loading (experimental, off unless asked).
    ("dlss_int8", 1),
    // `prompts` in the settings catalog: the button prompt looks (xbox360, ps4, steamdeck and the rest).
    ("prompts", 1),
    // `controls-catalog`, `controls-set` and `controls-reset`: the launcher's key editor (format 1).
    ("controls", 1),
    // `cost` lines in the settings catalog: what each option costs (GPU, VRAM, CPU, RAM; format 1).
    ("cost", 1),
    // `save-import`: a story save of the PlayStation 5 or the Xbox installed as a new slot (format 1).
    ("save_import", 1),
    // A preload run's `logs\prepare-progress.txt` and `logs\prepare-stop`, and `preload-status`.
    ("preload_progress", 1),
    // `benchmark`: a measured run on a copy of the data, its result file and share code (format 1);
    // 2: `--scene`, the result's `scene_sha256` and the refusal `bad_scene`.
    ("benchmark", 2),
    // `autoconfig`: the settings proposed for a frame rate from a benchmark's result (format 1).
    ("autoconfig", 1),
    // `report-bundle`: a crash's report in a zip, and the issue's title and body (format 1).
    ("report_bundle", 1),
    // `CLANCY_XESS_FG` up to 4 on any card with Intel's libraries of the XeSS SDK 3.0.2 (the limit off Intel's cards
    // lifted in memory, `CLANCY_XESS_FG_UNLOCK`), and off, 2x, 3x and 4x from the menu while the game runs.
    ("xess_mfg", 1),
    // `CLANCY_UPSCALER=xess`: Intel XeSS super resolution, any card, from `libxess.dll` in `CLANCY_XESS_PATH`.
    ("xess_sr", 1),
    // `mods\vise\vise_core.dll` started by clancy itself, without its `xinput1_4.dll` (`CLANCY_VISE`,
    // `script_host`), with the script fault recovery through its detour.
    ("vise", 1),
];

/// The command's output: [`FEATURES`], a line each.
pub(crate) fn text(features: &[(&str, u32)]) -> String {
    features.iter().map(|(name, version)| format!("{name}\t{version}\n")).collect()
}

/// Prints [`FEATURES`] to standard output.
pub(crate) fn run() -> anyhow::Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(text(FEATURES).as_bytes())?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_per_feature_a_tab_between_name_and_version() {
        assert_eq!(
            text(FEATURES),
            "shader_threads\t1\ndlss_int8\t1\nprompts\t1\ncontrols\t1\ncost\t1\nsave_import\t1\npreload_progress\t1\nbenchmark\t2\nautoconfig\t1\nreport_bundle\t1\nxess_mfg\t1\nxess_sr\t1\nvise\t1\n"
        );
        assert_eq!(text(&[("a", 1), ("b_c", 2)]), "a\t1\nb_c\t2\n");
        assert_eq!(text(&[]), "");
    }

    #[test]
    fn the_names_are_plain_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for (name, version) in FEATURES {
            assert!(!name.is_empty(), "an empty name");
            assert!(name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'), "{name}");
            assert!(*version >= 1, "{name}: versions start at 1");
            assert!(seen.insert(*name), "{name} twice");
        }
    }
}
