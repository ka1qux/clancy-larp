//! What each option of the menu over the game (F10) and of the launcher's
//! options page costs: card time (GPU), card memory (VRAM), processor time
//! (CPU) and PC memory (RAM), each as a level, a number where one was
//! measured, and a short text for the player.
//!
//! One list for both: the menu shows the row of the value picked under the
//! option's help (`clancy_hle::settings::look`), the launcher reads the same
//! rows from `clancy settings-catalog` (`cost` lines).
//!
//! An option has one row for any value (`*`): what the option costs at its
//! dearest value. A value may have a row of its own, which then wins over
//! `*` for that value; its levels are what the value adds over the option's
//! cheapest value (or the option off). The levels go by these marks:
//!
//! | Level | GPU (card time) | VRAM | CPU (processor time) | RAM |
//! |---|---|---|---|---|
//! | low | under ~3% of a frame | under ~100 MB | under ~3% of a frame, or a thread's background work | under ~200 MB |
//! | medium | ~3-10% | ~100-300 MB | ~3-10% | ~200 MB-1 GB |
//! | high | over ~10% | over ~300 MB | over ~10% | over 1 GB |
//!
//! [`Source::Measured`] means the row's number ([`Amount`]) was measured in
//! the game, on our PC or in players' logs; its levels then follow that
//! number for the resource it is of and judgement for the rest.
//! [`Source::Estimated`] means the whole row is judgement from what the
//! option does, with no number: nothing here is made up as a measure.

/// How much an option weighs on one resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    None,
    Low,
    Medium,
    High,
}

impl Level {
    /// As the catalogue writes it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Level::None => "none",
            Level::Low => "low",
            Level::Medium => "medium",
            Level::High => "high",
        }
    }
}

/// Where a row's figures come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Its number was measured in the game.
    Measured,
    /// Judged from what the option does; no number.
    Estimated,
}

impl Source {
    /// As the catalogue writes it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Source::Measured => "measured",
            Source::Estimated => "estimated",
        }
    }
}

/// The resources, in the order of [`Cost::levels`].
pub const RESOURCES: [&str; 4] = ["gpu", "vram", "cpu", "ram"];

/// A measured number: the message `cost.amount.<id>` with the numbers put
/// in its `{0}`, `{1}`... in the language's way of writing them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Amount {
    pub id: &'static str,
    pub numbers: &'static [f64],
}

/// One row of the list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cost {
    /// The option's key: a key of the settings file or of the menu's own
    /// file, as the catalogue lists it.
    pub key: &'static str,
    /// The value as kept, `*` for any value, `default` for the option left
    /// at default.
    pub value: &'static str,
    /// GPU, VRAM, CPU and RAM ([`RESOURCES`]).
    pub levels: [Level; 4],
    pub source: Source,
    /// The short text: the message `cost.text.<id>`.
    pub text: &'static str,
    pub amount: Option<Amount>,
}

/// A row's value for every value.
pub const ANY: &str = "*";

use Level::{High as H, Low as L, Medium as M, None as N};

const fn est(key: &'static str, value: &'static str, levels: [Level; 4], text: &'static str) -> Cost {
    Cost { key, value, levels, source: Source::Estimated, text, amount: None }
}

const fn all(key: &'static str, levels: [Level; 4], text: &'static str) -> Cost {
    est(key, ANY, levels, text)
}

const fn free(key: &'static str) -> Cost {
    all(key, [N, N, N, N], "none")
}

const fn measured(
    key: &'static str,
    value: &'static str,
    levels: [Level; 4],
    text: &'static str,
    id: &'static str,
    numbers: &'static [f64],
) -> Cost {
    Cost { key, value, levels, source: Source::Measured, text, amount: Some(Amount { id, numbers }) }
}

/// Every option's cost. An option has one `*` row, then the rows of its
/// values that differ from it.
pub const COSTS: &[Cost] = &[
    // --- Display ------------------------------------------------------------
    all("output", [L, M, N, N], "hdr"),
    est("output", "0", [N, N, N, N], "hdr"),
    measured("output", "1", [L, M, N, N], "hdr", "hdr_targets", &[77.0, 107.0]),
    free("display_mode"),
    all("resolution", [H, H, N, N], "resolution"),
    est("resolution", "3840x2160", [H, H, N, N], "resolution"),
    est("resolution", "5120x2160", [H, H, N, N], "resolution"),
    est("resolution", "5120x1440", [H, H, N, N], "resolution"),
    est("resolution", "3840x1600", [H, H, N, N], "resolution"),
    // Levels over 1280x720 from the night runs' slope at native render (1440p over 1080p: +6.3 ms, ~1 GB
    // for 1.6 Mpx, `cost-runs` 21/12): ~13% of the frame and ~630 MB a Mpx; an upscaler makes it less.
    est("resolution", "3440x1440", [H, H, N, N], "resolution"),
    est("resolution", "2560x1440", [H, H, N, N], "resolution"),
    est("resolution", "3840x1080", [H, H, N, N], "resolution"),
    est("resolution", "2560x1080", [H, H, N, N], "resolution"),
    // One run against our test settings (2560x1440, native render, RX 7800 XT, cap 60), past 3 sigma of 12 bases.
    measured("resolution", "1920x1080", [H, H, N, N], "resolution", "run_delta", &[-6.3, -20.9, -1016.0]),
    est("resolution", "1664x936", [M, H, N, N], "resolution"),
    est("resolution", "1600x900", [M, H, N, N], "resolution"),
    est("resolution", "1280x720", [N, N, N, N], "resolution"),
    all("frame_rate", [H, N, H, N], "frame_rate"),
    est("frame_rate", "30", [N, N, N, N], "frame_rate"),
    est("frame_rate", "40", [L, N, L, N], "frame_rate"),
    est("frame_rate", "60", [M, N, M, N], "frame_rate"),
    all("vsync", [N, N, N, N], "vsync"),
    all("sync_interval", [N, N, N, N], "vsync"),
    all("gamma", [N, N, N, N], "look_only"),
    all("exposure", [N, N, N, N], "look_only"),
    all("hdr", [L, M, N, N], "hdr"),
    measured("hdr", "on", [L, M, N, N], "hdr", "hdr_targets", &[77.0, 107.0]),
    est("hdr", "off", [N, N, N, N], "hdr"),
    all("hdr_paper_white", [N, N, N, N], "look_only"),
    all("hdr_peak_nits", [N, N, N, N], "look_only"),
    all("vignette", [L, N, N, N], "screen_effect"),
    all("film_grain", [L, N, N, N], "screen_effect"),
    all("lens_flares", [L, N, N, N], "screen_effect"),
    all("depth_of_field", [L, N, N, N], "screen_effect"),
    all("heat_haze", [L, N, N, N], "screen_effect"),
    all("fov_third_on_foot", [L, N, L, N], "fov"),
    all("fov_third_vehicle", [L, N, L, N], "fov"),
    all("fov_first_on_foot", [L, N, L, N], "fov"),
    all("fov_first_vehicle", [L, N, L, N], "fov"),
    free("language"),
    all("weather_fix", [N, N, N, N], "none"),
    all("rain_fix", [L, N, N, N], "rain"),
    // Not measured: what the title does with fewer probes and two tile lists after Ultra.
    all("gi_after_ultra", [L, L, N, N], "gi_after_ultra"),
    est("gi_after_ultra", "off", [N, N, N, N], "gi_after_ultra"),
    all("crowd_density", [L, L, M, L], "population"),
    est("crowd_density", "25%", [N, N, N, N], "population"),
    est("crowd_density", "50%", [N, N, L, N], "population"),
    est("crowd_density", "75%", [L, N, L, L], "population"),
    all("traffic_density", [L, L, M, L], "population"),
    est("traffic_density", "25%", [N, N, N, N], "population"),
    est("traffic_density", "50%", [N, N, L, N], "population"),
    est("traffic_density", "75%", [L, N, L, L], "population"),
    free("stretch"),
    // --- Controls -----------------------------------------------------------
    free("sensitivity"),
    free("invert_y"),
    free("wheel_invert"),
    free("first_person"),
    free("vehicle_auto_center"),
    free("flight_mouse"),
    free("controls"),
    free("prompts"),
    free("ds_triggers"),
    free("ds_trigger_strength"),
    free("ds_lightbar"),
    all("ds_haptics", [N, N, L, N], "haptics"),
    est("ds_haptics", "0", [N, N, N, N], "haptics"),
    free("haptics_gain"),
    // --- HUD and panels -----------------------------------------------------
    free("hud_placement"),
    free("hud_scale"),
    // Past 16:9 only: the interface's two targets at the stage's width (5160 or 7680 instead of 3840
    // pixels, 2160 high): ~25 MB more at 21:9 and ~67 MB at 32:9 (`ui_pool_bytes_for_layout`).
    all("ultrawide_menus", [L, L, N, N], "interface_width"),
    est("ultrawide_menus", "off", [N, N, N, N], "interface_width"),
    // About 80 us of a thread of its own each second; the card is painted only while it shows.
    free("perf_warnings"),
    free("advisor"),
    // The medium panel's paint, one at a time, at 1080p (test `overlay_cards_cost`, release): 4 paints a second.
    measured("perf_overlay", ANY, [N, N, L, N], "panel", "panel_paint", &[4.4, 17.6]),
    est("perf_overlay", "mini", [N, N, L, N], "panel"),
    est("perf_overlay", "0", [N, N, N, N], "panel"),
    free("panel_corner"),
    free("panel_scale"),
    free("panel_opacity"),
    free("panel_color"),
    free("panel_small_detail"),
    // --- Memory -------------------------------------------------------------
    all("stream_budget", [N, H, N, N], "stream_budget"),
    all("card_budget", [N, N, N, N], "card_budget"),
    all("nvapi_cvv", [N, L, N, N], "cvv"),
    est("nvapi_cvv", "off", [N, N, N, N], "cvv"),
    // --- Upscaling ----------------------------------------------------------
    all("upscaler", [L, L, N, N], "upscaler"),
    all("scaling_mode", [H, M, N, N], "render_scale"),
    measured("upscaler_mode", ANY, [H, H, N, N], "upscaler_mode", "alias_native", &[985.0]),
    measured("upscaler_mode", "native", [H, H, N, N], "upscaler_mode", "alias_native", &[985.0]),
    measured("upscaler_mode", "ultra quality", [H, H, N, N], "upscaler_mode", "alias_scaled", &[691.0, 985.0]),
    // One run each against our test settings (native render), past 3 sigma of 12 bases; levels over ultra performance.
    measured("upscaler_mode", "quality", [H, H, N, N], "upscaler_mode", "run_delta", &[-6.5, -21.4, -1242.0]),
    measured("upscaler_mode", "balanced", [H, H, N, N], "upscaler_mode", "run_delta", &[-7.0, -23.1, -1402.0]),
    measured("upscaler_mode", "performance", [M, M, N, N], "upscaler_mode", "run_delta", &[-7.4, -24.5, -2076.0]),
    measured("upscaler_mode", "ultra performance", [N, N, N, N], "upscaler_mode", "run_delta", &[-10.3, -34.1, -2325.0]),
    // The upscaling pass on one RX 7800 XT at 2560x1440, FSR at native (night of 21/12, two runs
    // each): INT8 2.24 ms, INT8 for RX 6000 1.59, Lite 0.95, FSR 3 0.89. No RX 6000 card measured;
    // levels over Lite, the cheapest.
    measured("fsr4_model", ANY, [M, N, N, N], "upscaler_model", "fsr4_pass", &[2.24, 0.89]),
    measured("fsr4_model", "int8", [M, N, N, N], "upscaler_model", "fsr4_pass", &[2.24, 0.89]),
    measured("fsr4_model", "int8-rdna2", [L, N, N, N], "upscaler_model", "fsr4_pass", &[1.59, 0.89]),
    measured("fsr4_model", "lite", [N, N, N, N], "upscaler_model", "fsr4_pass", &[0.95, 0.89]),
    all("dlss_rr", [M, L, N, N], "ray_reconstruction"),
    // Not measured: a compute pass at the output size. Card memory by the count: two RGBA16F histories (2 x 66 MB at
    // 3840x2160) and a copy of the output (33 or 66 MB): 166 to 199 MB at 4K, 74 to 88 MB at 1440p.
    all("dlss_stabilise", [L, M, N, N], "stabilise"),
    est("dlss_stabilise", "off", [N, N, N, N], "stabilise"),
    est("dlss_rr", "off", [N, N, N, N], "ray_reconstruction"),
    // AMD's own figures for its denoiser on an RX 9070 XT (one signal, indirect specular: 1920x1080 2.6 ms, about
    // 280 MB; 2560x1440 5.3 ms, about 460 MB) are theirs, not measured in the game: estimated.
    all("fsr_ray_regen", [H, H, N, N], "ray_regeneration"),
    est("fsr_ray_regen", "off", [N, N, N, N], "ray_regeneration"),
    // Its authors' figures for the network alone, outside the game, on one RX 7900 XTX (1920x1080
    // 9.3 ms and 826 MB; 2560x1440 15.2 ms and 1.2 GB) are theirs, not measured in the game:
    // estimated.
    all("neural_rendering", [H, H, N, N], "neural_rendering"),
    est("neural_rendering", "off", [N, N, N, N], "neural_rendering"),
    all("title_denoisers", [L, N, N, N], "denoisers"),
    est("title_denoisers", "off", [N, N, N, N], "denoisers"),
    all("upscaler_sharpening", [L, N, N, N], "sharpening"),
    est("upscaler_sharpening", "off", [N, N, N, N], "sharpening"),
    all("taa", [L, L, N, N], "title_quality"),
    all("texture_detail", [N, H, N, N], "texture_detail"),
    est("texture_detail", "1 level down", [N, M, N, N], "texture_detail"),
    est("texture_detail", "2 levels down", [N, N, N, N], "texture_detail"),
    // --- Frames -------------------------------------------------------------
    // No number for frame generation as such: the one measured is one generator's (below).
    all("frame_generation", [H, M, L, L], "frame_generation"),
    est("frame_generation", "off", [N, N, N, N], "frame_generation"),
    est("frame_generation", "2x", [M, M, L, L], "frame_generation"),
    all("frame_generator", [M, M, L, L], "frame_generator"),
    // The context of this generator in a player's log (RX 7600); the others are not measured.
    // Its 2x pass in one night run (AMD card, past 3 sigma), and its context in a player's log.
    measured("frame_generator", "fsr", [M, M, L, L], "frame_generator", "fg_run", &[2.5, 8.4, 119.0]),
    est("frame_generator", "dlss", [M, M, L, L], "frame_generator"),
    est("frame_generator", "xess", [M, M, L, L], "frame_generator"),
    all("fg_backend", [N, N, L, N], "frame_generator"),
    all("mfg_unlocker", [N, N, N, N], "frame_generator"),
    all("reflex", [N, N, N, N], "latency"),
    all("reflex_warp", [L, L, N, N], "frame_warp"),
    est("reflex_warp", "off", [N, N, N, N], "frame_warp"),
    all("antilag2", [N, N, N, N], "latency"),
    all("motion_blur", [L, N, N, N], "screen_effect"),
    all("motion_blur_limit", [L, N, N, N], "tuning"),
    all("motion_blur_scale", [L, N, N, N], "tuning"),
    // --- The title's own fields (not measured on PC) ------------------------
    all("desired_fps", [N, N, N, N], "no_reader"),
    // The night runs (one each, 2560x1440 native, RX 7800 XT): only what passed 3 sigma of the 12 bases.
    all("directional_shadow_quality", [L, M, L, N], "shadows"),
    measured("directional_shadow_quality", "ultra", [L, M, L, N], "shadows", "run_gpu", &[0.5, 1.5]),
    all("global_illumination_quality", [H, M, N, N], "gi"),
    measured("global_illumination_quality", "ultra", [H, M, N, N], "gi", "run_gpu", &[18.2, 60.1]),
    all("graphics_quality_preset", [N, N, N, N], "no_reader"),
    all("lighting_quality", [M, L, N, N], "title_quality"),
    all("local_shadow_quality", [M, H, L, N], "shadows"),
    measured("local_shadow_quality", "ultra", [M, H, L, N], "shadows", "run_delta", &[1.2, 4.0, 1666.0]),
    all("mirror_quality", [M, L, L, N], "reflections"),
    all("particle_quality", [M, L, L, N], "title_quality"),
    all("reflection_quality", [H, M, N, N], "reflections"),
    all("subsurface_scatter_quality", [L, L, N, N], "title_quality"),
    all("tessellation", [M, N, N, N], "title_quality"),
    all("texture_quality", [N, N, N, N], "no_reader"),
    all("volumetrics_quality", [M, L, N, N], "volumetrics"),
    all("water_quality", [M, L, L, N], "water"),
    all("async_compute_enabled", [N, N, N, N], "queues"),
    all("alpha_transmission", [L, N, N, N], "title_quality"),
    measured("bvh_quality", ANY, [M, H, L, N], "bvh", "rt_structures", &[343.0, 357.0]),
    all("damage_models_enabled", [N, N, L, N], "title_quality"),
    all("decal_quality", [L, L, N, N], "title_quality"),
    all("decoration_texture_shift", [N, L, N, N], "texture_limit"),
    all("deepsurface_quality", [L, L, N, N], "title_quality"),
    all("directional_screen_space_shadow_quality", [L, N, N, N], "shadows"),
    all("fur_display_quality", [L, N, N, N], "title_quality"),
    all("grass_lod", [M, L, L, N], "distance"),
    all("hair_gpu_memory_budget", [N, M, N, N], "hair_budget"),
    all("hair_simulation_quality", [L, N, L, N], "title_quality"),
    all("object_detail_distance", [M, M, M, L], "distance"),
    all("texture_distance_all", [L, M, L, N], "texture_distance"),
    all("texture_distance_high_mat", [L, M, L, N], "texture_distance"),
    all("texture_distance_medium_mat", [L, M, L, N], "texture_distance"),
    all("texture_distance_low_mat", [L, M, L, N], "texture_distance"),
    all("texture_distance_buildings", [L, M, L, N], "texture_distance"),
    all("texture_distance_objects", [L, M, L, N], "texture_distance"),
    all("texture_distance_hd_models", [L, M, L, N], "texture_distance"),
    all("texture_distance_lone_hd", [L, M, L, N], "texture_distance"),
    all("texture_distance_distant", [L, M, L, N], "texture_distance"),
    all("texture_distance_far_1", [L, M, L, N], "texture_distance"),
    all("texture_distance_far_2", [L, M, L, N], "texture_distance"),
    all("texture_distance_far_3", [L, M, L, N], "texture_distance"),
    all("texture_distance_far_4", [L, M, L, N], "texture_distance"),
    all("small_cull_threshold", [L, N, L, N], "distance"),
    all("texture_upgrades_a_frame", [N, N, L, N], "texture_upgrades"),
    all("texture_streaming_quality", [N, M, L, N], "texture_limit"),
    all("lens_flares_screen_res_div_exponent", [L, N, N, N], "tuning"),
    all("people_texture_limit", [N, M, N, N], "texture_limit"),
    all("people_props_texture_limit", [N, L, N, N], "texture_limit"),
    all("pom_quality", [L, N, N, N], "title_quality"),
    all("rt_directional_shadows", [M, L, L, N], "rt_shadows"),
    measured("rt_directional_shadows", "ultra", [L, L, L, N], "rt_shadows", "run_gpu", &[0.5, 1.5]),
    all("rt_local_shadows", [H, L, L, N], "rt_shadows"),
    measured("rt_local_shadows", "ultra", [H, L, L, N], "rt_shadows", "run_gpu", &[5.5, 18.2]),
    all("rt_lod_light_shadows", [M, N, N, N], "rt_shadows"),
    all("rt_dynamic_shadows", [M, L, L, N], "rt_shadows"),
    all("shadow_alpha_shadow_quality", [L, L, N, N], "shadows"),
    all("shadow_alpha_tinted_shadows", [L, L, N, N], "shadows"),
    all("shadow_grass_shadows", [M, N, N, N], "shadows"),
    all("shadow_long_shadows", [L, L, N, N], "shadows"),
    all("shadow_particle_shadows", [L, N, N, N], "shadows"),
    all("shadow_soft_shadows", [M, N, N, N], "shadows"),
    all("sharpen_intensity", [N, N, N, N], "no_reader"),
    all("ssro_sample_count", [M, N, N, N], "title_quality"),
    all("transfer_queues_enabled", [N, N, N, N], "queues"),
    all("tree_quality", [M, L, L, N], "title_quality"),
    all("tree_tessellation_enabled", [L, N, N, N], "title_quality"),
    all("imposter_quality", [L, L, N, N], "title_quality"),
    all("vehicle_lod_bias", [L, L, L, N], "distance"),
    all("vehicle_texture_limit", [N, M, N, N], "texture_limit"),
    all("vehicle_hd_count", [L, M, L, L], "distance"),
    all("volumetrics_lighting_quality", [M, N, N, N], "volumetrics"),
    all("volumetrics_raymarch_resolution_unclamped", [H, L, N, N], "volumetrics"),
    all("water_lighting_quality", [L, N, N, N], "water"),
    all("water_reflection_res_x", [M, L, N, N], "water"),
    all("water_reflection_res_y", [M, L, N, N], "water"),
    all("water_reflection_ssr", [L, N, N, N], "water"),
    all("water_simulation_quality", [L, L, L, N], "water"),
    all("water_surface_wave_sim_quality", [L, N, L, N], "water"),
    all("water_tessellation_quality", [L, N, N, N], "water"),
    all("weapon_texture_limit", [N, L, N, N], "texture_limit"),
    all("world_height_shadow_quality", [L, L, N, N], "shadows"),
    all("map_msaa", [L, L, N, N], "title_quality"),
    all("vrs_enabled", [N, N, N, N], "queues"),
    all("timecycle_quality", [L, N, N, N], "title_quality"),
    all("texture_level_bias", [L, M, N, N], "texture_limit"),
];

/// The option's row for `value` (its value as kept, `default` when left at
/// default), else its row for any value.
pub fn of(key: &str, value: Option<&str>) -> Option<&'static Cost> {
    let own = value.and_then(|v| COSTS.iter().find(|c| c.key == key && c.value == v));
    own.or_else(|| COSTS.iter().find(|c| c.key == key && c.value == ANY))
}

/// The option's rows: the one for any value first, then those of its values.
pub fn rows(key: &str) -> impl Iterator<Item = &'static Cost> + '_ {
    let any = COSTS.iter().filter(move |c| c.key == key && c.value == ANY);
    any.chain(COSTS.iter().filter(move |c| c.key == key && c.value != ANY))
}

/// A number as `decimal` (the language's decimal mark) writes it: whole
/// numbers bare, others with one decimal.
pub fn number(n: f64, decimal: &str) -> String {
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        format!("{n:.1}").replace('.', decimal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SETTINGS;

    #[test]
    fn every_key_has_one_row_for_any_value_and_no_row_twice() {
        let mut seen = std::collections::HashSet::new();
        for c in COSTS {
            assert!(seen.insert((c.key, c.value)), "{} {} twice", c.key, c.value);
            assert!(COSTS.iter().any(|a| a.key == c.key && a.value == ANY), "{}: no row for any value", c.key);
            assert!(!c.text.is_empty() && c.text.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{}", c.text);
        }
    }

    #[test]
    fn the_row_for_any_value_is_the_dearest() {
        for c in COSTS.iter().filter(|c| c.value != ANY) {
            let any = of(c.key, None).expect("a row for any value");
            for (r, (own, most)) in RESOURCES.iter().zip(c.levels.iter().zip(any.levels)) {
                assert!(*own <= most, "{} {}: {r} above the row for any value", c.key, c.value);
            }
        }
    }

    #[test]
    fn a_measured_row_has_its_number_and_an_estimated_one_none() {
        for c in COSTS {
            match c.source {
                Source::Measured => assert!(c.amount.is_some_and(|a| !a.numbers.is_empty()), "{} {}", c.key, c.value),
                Source::Estimated => assert!(c.amount.is_none(), "{} {}: a number marked estimated", c.key, c.value),
            }
        }
    }

    #[test]
    fn every_option_of_the_settings_file_has_a_cost_and_its_values_are_its_own() {
        for s in SETTINGS {
            assert!(of(s.key, None).is_some(), "{} has no cost", s.key);
        }
        for c in COSTS.iter().filter(|c| c.value != ANY && c.value != "default") {
            if let Some(s) = SETTINGS.iter().find(|s| s.key == c.key) {
                assert!(s.choices.iter().any(|ch| ch.text == c.value), "{} has no value {}", c.key, c.value);
            }
        }
    }

    #[test]
    fn frame_generation_carries_no_one_generators_number() {
        // The number measured is the FSR generator's: only its own value shows it, never DLSS's
        // nor frame generation as such (what an NVIDIA card sees by default).
        for value in [None, Some("2x"), Some("4x")] {
            assert!(of("frame_generation", value).expect("frame_generation").amount.is_none(), "{value:?}");
        }
        assert!(of("frame_generator", None).expect("any").amount.is_none());
        assert!(of("frame_generator", Some("dlss")).expect("dlss").amount.is_none());
        assert!(of("frame_generator", Some("mvfg")).expect("mvfg").amount.is_none());
        assert_eq!(of("frame_generator", Some("fsr")).and_then(|c| c.amount).map(|a| a.id), Some("fg_run"));
        for id in ["fg_run"] {
            assert!(COSTS.iter().filter(|c| c.amount.is_some_and(|a| a.id == id)).all(|c| c.value == "fsr"), "{id}");
        }
    }

    #[test]
    fn a_value_row_wins_over_the_row_for_any_value() {
        assert_eq!(of("upscaler_mode", Some("quality")).map(|c| c.value), Some("quality"));
        assert_eq!(of("upscaler_mode", Some("default")).map(|c| c.value), Some(ANY));
        assert_eq!(of("hdr", None).map(|c| c.value), Some(ANY));
        assert!(of("no_such_option", None).is_none());
        let keys: Vec<&str> = rows("hdr").map(|c| c.value).collect();
        assert_eq!(keys, [ANY, "on", "off"]);
    }

    #[test]
    fn numbers_take_the_languages_decimal_mark() {
        assert_eq!(number(985.0, ","), "985");
        assert_eq!(number(1.5, ","), "1,5");
        assert_eq!(number(0.65, "."), "0.7");
        assert_eq!(number(3.0, "."), "3");
    }
}
