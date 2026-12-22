use std::path::{Path, PathBuf};

/// Lists replacement sources, returning an error instead of silently treating
/// a missing or unreadable source directory as an empty replacement set.
pub(crate) fn source_files(sources: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(sources).map_err(|e| {
        format!(
            "{}: cannot read replacement shader sources: {e}",
            sources.display()
        )
    })?;
    collect_paths(sources, entries.map(|entry| entry.map(|e| e.path())))
}

/// Collects the listed paths, failing on the first entry the directory
/// could not be read past, so a listing cut short is not taken for a
/// smaller replacement set.
pub(crate) fn collect_paths(
    sources: &Path,
    entries: impl Iterator<Item = std::io::Result<PathBuf>>,
) -> Result<Vec<PathBuf>, String> {
    entries.collect::<std::io::Result<Vec<_>>>().map_err(|e| {
        format!(
            "{}: cannot enumerate replacement shader sources: {e}",
            sources.display()
        )
    })
}

/// Whether a replacement's source has a form for host waves of any width as
/// well: a line `#ifdef CLANCY_WAVE_ANY` or `#ifndef CLANCY_WAVE_ANY`. The
/// build compiles that form, with `CLANCY_WAVE_ANY` defined, into the output's
/// `wave-any/` folder, which the layer takes on an Intel card.
pub(crate) fn uses_wave_any(source: &str) -> bool {
    source.lines().any(|line| {
        let line = line.trim();
        line.strip_prefix("#ifdef")
            .or_else(|| line.strip_prefix("#ifndef"))
            .is_some_and(|rest| rest.trim() == "CLANCY_WAVE_ANY")
    })
}

/// Whether a replacement's source stores or reads the local shadows' atlas through its layout's
/// include: a line `#include "shadow_atlas.hlsli"`. The build compiles it again, with
/// `CLANCY_ATLAS_CONSOLE` defined (the console's layout), into the output's `atlas-console/`
/// folder, which the layer takes with `CLANCY_SHADOW_ATLAS=0`.
pub(crate) fn uses_shadow_atlas(source: &str) -> bool {
    source.lines().any(|line| {
        line.trim()
            .strip_prefix("#include")
            .is_some_and(|rest| matches!(rest.trim(), "\"shadow_atlas.hlsli\"" | "<shadow_atlas.hlsli>"))
    })
}
