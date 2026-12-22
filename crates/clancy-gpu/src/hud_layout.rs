//! Experimental minimap placement and scale, applied before HUD composition.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

static EDGES: AtomicBool = AtomicBool::new(false);
static SCALE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static LIVE: AtomicBool = AtomicBool::new(false);
static ACTIVE_STAGE: AtomicU64 = AtomicU64::new(0);
/// The `ultrawide_menus` option (`CLANCY_UW_MENUS`): on unless asked off.
static WIDE_MENUS_ASKED: AtomicBool = AtomicBool::new(true);
/// The stage of the output's shape the title lays its interface out on in
/// this run, once it is placed (0: none, the 16:9 stage).
static WIDE_STAGE: AtomicU64 = AtomicU64::new(0);
/// Asked for on a wide output, but left out at start (another build, the
/// Series S profile, or the title's bytes not as expected).
static WIDE_MENUS_LEFT_OUT: AtomicBool = AtomicBool::new(false);

pub fn enable_live(stage: (u32, u32)) {
    set_active_virtual_size(stage);
    LIVE.store(true, Ordering::Release);
}

pub fn live() -> bool {
    LIVE.load(Ordering::Acquire)
}

pub fn set_active_virtual_size(stage: (u32, u32)) {
    ACTIVE_STAGE.store(u64::from(stage.0) | u64::from(stage.1) << 32, Ordering::Release);
}

pub fn active_virtual_size() -> Option<(u32, u32)> {
    let value = ACTIVE_STAGE.load(Ordering::Acquire);
    (value != 0).then_some((value as u32, (value >> 32) as u32))
}

pub fn ask_placement(value: f64) {
    EDGES.store(value == 1.0, Ordering::Relaxed);
}

pub fn ask_scale(value: f64) {
    let value = if value.is_finite() { value.clamp(0.5, 1.5) as f32 } else { 1.0 };
    SCALE.store(value.to_bits(), Ordering::Relaxed);
}

/// `CLANCY_EXPERIMENTAL_VIRTUAL_HUD=1`: the experimental virtual HUD, read
/// once for the run. Every reader of the switch asks here, so all agree.
pub fn virtual_hud() -> bool {
    static VIRTUAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VIRTUAL.get_or_init(|| {
        let value = std::env::var("CLANCY_EXPERIMENTAL_VIRTUAL_HUD").ok();
        virtual_hud_said(value.as_deref())
    })
}

fn virtual_hud_said(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// The `ultrawide_menus` option, read before the title starts: whether the
/// interface may take the output's shape on a screen wider than 16:9.
pub fn ask_wide_menus(value: Option<f64>) {
    WIDE_MENUS_ASKED.store(value.is_none_or(|v| v >= 0.5), Ordering::Relaxed);
}

pub fn wide_menus_asked() -> bool {
    WIDE_MENUS_ASKED.load(Ordering::Relaxed)
}

/// The stage the title lays its interface out on for the menus to reach the
/// screen edges: the output's own shape, 2160 high (the height the interface
/// is made for, so text and buttons keep their 4K size), e.g. 5160x2160 on
/// 3440x1440 and 7680x2160 on 5120x1440. `None` on an output narrower than
/// [`WIDE_MENUS_FROM`] (37:20, 1.85:1), which keeps the title's 3840x2160
/// stage: 16:9, 16:10, and the screens a hair wider than 16:9 (1366x768,
/// 1.779:1, gave a stage of 3842 pixels and a HUD of other rows for nothing).
pub fn wide_menus_stage(output: (u32, u32)) -> Option<(u32, u32)> {
    let (width, height) = output;
    let (w, h) = WIDE_MENUS_FROM;
    if height == 0 || u64::from(width) * u64::from(h) < u64::from(height) * u64::from(w) {
        return None;
    }
    virtual_size(output, true, 1.0)
}

/// The least shape, width to height, the menus are spread at: 1.85:1, past
/// every 16:9 size rounded to whole pixels and below 2560x1080 (2.37:1).
pub const WIDE_MENUS_FROM: (u32, u32) = (37, 20);

/// Why the HUD placement and HUD scale rows do nothing in this run: the
/// locale key of the reason, while the menus' wide stage lays the HUD out
/// with them (under the experimental virtual HUD the rows choose its stage
/// and act).
pub fn hud_rows_unused() -> Option<&'static str> {
    hud_rows_unused_why(wide_stage().is_some())
}

fn hud_rows_unused_why(wide: bool) -> Option<&'static str> {
    wide.then_some("status.hud_follows_menus")
}

/// The HUD rows' line in the menu: the reason they do nothing, if so.
pub fn hud_rows_status() -> String {
    hud_rows_unused().map(|key| clancy_core::i18n::text(key).to_owned()).unwrap_or_default()
}

/// The wide stage is in the title for this run (`apps/clancy` after its
/// patches went in).
pub fn set_wide_stage(stage: (u32, u32)) {
    WIDE_STAGE.store(u64::from(stage.0) | u64::from(stage.1) << 32, Ordering::Release);
    set_active_virtual_size(stage);
}

/// The wide stage was asked for on a wide output but not placed.
pub fn wide_menus_left_out() {
    WIDE_MENUS_LEFT_OUT.store(true, Ordering::Relaxed);
}

/// The wide stage of this run, if one was placed.
pub fn wide_stage() -> Option<(u32, u32)> {
    let value = WIDE_STAGE.load(Ordering::Acquire);
    (value != 0).then_some((value as u32, (value >> 32) as u32))
}

/// The `ultrawide_menus` row's line in the menu: the stage in use, or why
/// there is none.
pub fn wide_menus_status() -> String {
    match wide_stage() {
        Some((width, height)) => format!("the interface spans {width}x{height}"),
        None if clancy_core::NATIVE_OUTPUT.get().is_none() => "nothing to do: the screen is not wider than 16:9".to_owned(),
        None if virtual_hud() => "the experimental virtual HUD lays the interface out".to_owned(),
        None if WIDE_MENUS_LEFT_OUT.load(Ordering::Relaxed) => "left out at start (see the log)".to_owned(),
        None if wide_menus_asked() => "on from the next start".to_owned(),
        None => String::new(),
    }
}

/// Whether the title's interface size is ours in this run: the experimental
/// virtual HUD's, or the wide stage of the menus.
pub fn stage_redirected() -> bool {
    virtual_hud() || wide_stage().is_some()
}

pub(crate) fn active() -> bool {
    !stage_redirected()
        && clancy_core::NATIVE_OUTPUT.get().is_some()
        && (EDGES.load(Ordering::Relaxed) || f32::from_bits(SCALE.load(Ordering::Relaxed)) != 1.0)
}

/// Virtual dimensions used for layout. A larger virtual surface makes the
/// authored UI proportionally smaller when the title maps it to the output.
/// The centered mode uses the 16:9 authored stage, while the edge mode
/// spans the actual output aspect ratio.
pub(crate) fn virtual_size(output: (u32, u32), edges: bool, scale: f32) -> Option<(u32, u32)> {
    let (width, height) = output;
    if width == 0 || height == 0 || !scale.is_finite() || !(0.5..=1.5).contains(&scale) {
        return None;
    }
    let base_height = 2160.0_f64 / f64::from(scale);
    let base_width = if edges {
        base_height * f64::from(width) / f64::from(height)
    } else {
        base_height * 16.0 / 9.0
    };
    if base_width > 16384.0 || base_height > 16384.0 {
        return None;
    }
    Some((base_width.round() as u32, base_height.round() as u32))
}

/// Whether the screen-edge layout was selected for this run.
pub fn selected_edges() -> bool {
    EDGES.load(Ordering::Relaxed)
}

/// Read the choices fixed for this run before title initialization.
pub fn selected_virtual_size(output: (u32, u32)) -> Option<(u32, u32)> {
    virtual_size(
        output,
        EDGES.load(Ordering::Relaxed),
        f32::from_bits(SCALE.load(Ordering::Relaxed)),
    )
}

pub(crate) fn viewport(
    original: windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT,
    minimap: bool,
) -> Option<windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT> {
    if !active() {
        return None;
    }
    let &(width, height) = clancy_core::NATIVE_OUTPUT.get()?;
    let edges = EDGES.load(Ordering::Relaxed);
    let scale = f32::from_bits(SCALE.load(Ordering::Relaxed));
    let (left, top, viewport_width, viewport_height) =
        viewport_rect((width, height), minimap, edges, scale)?;
    Some(windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT {
        TopLeftX: left,
        TopLeftY: top,
        Width: viewport_width,
        Height: viewport_height,
        ..original
    })
}

fn viewport_rect(
    output: (u32, u32),
    minimap: bool,
    selected_edges: bool,
    selected_scale: f32,
) -> Option<(f32, f32, f32, f32)> {
    let scale = if minimap { selected_scale } else { 1.0 };
    let edges = minimap && selected_edges;
    // The title lays its interface out on a 16:9 stage of 3840x2160, which the
    // interface plane then spreads over the whole output. So the share of the
    // stage a 16:9 part of the output takes comes from the 16:9 stage in both
    // placements: at the screen edge the radar keeps its shape and only moves
    // to the left. On a 16:9 output the share is the whole stage either way.
    let (stage_width, stage_height) = virtual_size(output, false, 1.0)?;
    let (width, height) = output;
    let ratio = (height as f32 * stage_width as f32) / (width as f32 * stage_height as f32);
    virtual_size(output, edges, scale)?;
    let left = if edges { 0.0 } else { 1920.0 * (1.0 - ratio) };
    Some((
        left,
        2160.0 * (1.0 - scale),
        3840.0 * ratio * scale,
        2160.0 * scale,
    ))
}

#[cfg(test)]
mod tests {
    use super::{hud_rows_unused_why, viewport_rect, virtual_hud_said, virtual_size, wide_menus_stage};

    /// Screens a hair wider than 16:9 (1366x768, 1360x768) keep the title's
    /// stage; 2560x1080 (21:9) and the rest past 1.85:1 get the wide one.
    #[test]
    fn only_screens_from_1_85_to_1_get_the_wide_stage() {
        assert_eq!(wide_menus_stage((1366, 768)), None);
        assert_eq!(wide_menus_stage((1360, 768)), None);
        assert_eq!(wide_menus_stage((1920, 1080)), None);
        assert_eq!(wide_menus_stage((1920, 1200)), None);
        assert_eq!(wide_menus_stage((2560, 1080)), Some((5120, 2160)));
        // At the line: 1.85:1 itself is wide, a pixel less is not.
        assert_eq!(wide_menus_stage((1998, 1080)), Some((3996, 2160)));
        assert_eq!(wide_menus_stage((1997, 1080)), None);
    }

    /// The HUD rows say why they do nothing only while the wide stage is in.
    #[test]
    fn the_hud_rows_say_why_with_the_wide_stage() {
        assert_eq!(hud_rows_unused_why(true), Some("status.hud_follows_menus"));
        assert_eq!(hud_rows_unused_why(false), None);
        assert!(clancy_core::i18n::lookup("status.hud_follows_menus").is_some());
    }

    /// 21:9 and 32:9: the interface is laid out on a stage of the output's
    /// shape, 2160 high, so the menus reach the screen edges at the size
    /// they have on a 4K screen.
    #[test]
    fn wide_menus_take_the_output_shape_at_4k_height() {
        assert_eq!(wide_menus_stage((2560, 1080)), Some((5120, 2160)));
        assert_eq!(wide_menus_stage((3440, 1440)), Some((5160, 2160)));
        assert_eq!(wide_menus_stage((3840, 1600)), Some((5184, 2160)));
        assert_eq!(wide_menus_stage((5120, 2160)), Some((5120, 2160)));
        assert_eq!(wide_menus_stage((3840, 1080)), Some((7680, 2160)));
        assert_eq!(wide_menus_stage((5120, 1440)), Some((7680, 2160)));
        assert_eq!(wide_menus_stage((7680, 2160)), Some((7680, 2160)));
        for output in [(2560, 1080), (3440, 1440), (3840, 1600), (5120, 2160), (3840, 1080), (5120, 1440), (7680, 2160)] {
            let (width, height) = wide_menus_stage(output).unwrap();
            // The output's shape, so the plane is spread over it unstretched.
            let stage = f64::from(width) / f64::from(height);
            let screen = f64::from(output.0) / f64::from(output.1);
            assert!((stage - screen).abs() / screen < 0.001, "{output:?}");
            // The 16:9 middle is the 3840x2160 the menus are drawn for.
            assert_eq!(height, 2160);
            assert!(width > 3840);
        }
    }

    /// 16:9, and anything not wider (16:10, 4:3, portrait): no stage of
    /// ours, the title keeps its own 3840x2160 one and nothing changes.
    #[test]
    fn a_16_9_output_keeps_the_title_stage() {
        for output in [(1280, 720), (1600, 900), (1920, 1080), (2560, 1440), (3840, 2160), (7680, 4320)] {
            assert_eq!(wide_menus_stage(output), None, "{output:?}");
        }
        for output in [(1920, 1200), (2560, 1600), (1024, 768), (1440, 2560), (0, 0), (3440, 0)] {
            assert_eq!(wide_menus_stage(output), None, "{output:?}");
        }
        // A stage past the largest texture is not made.
        assert_eq!(wide_menus_stage((16384, 360)), None);
    }

    /// cmd keeps the space in `set CLANCY_EXPERIMENTAL_VIRTUAL_HUD=1 && clancy ...`.
    #[test]
    fn the_virtual_hud_switch_ignores_surrounding_whitespace() {
        for on in ["1", "1 ", " 1", "1\r\n"] {
            assert!(virtual_hud_said(Some(on)), "{on:?} turns it on");
        }
        for off in ["0", "", " ", "10", "on"] {
            assert!(!virtual_hud_said(Some(off)), "{off:?} leaves it off");
        }
        assert!(!virtual_hud_said(None));
    }

    #[test]
    fn virtual_dimensions_preserve_layout_across_aspects_and_scales() {
        assert_eq!(virtual_size((3440, 1440), false, 1.0), Some((3840, 2160)));
        assert_eq!(virtual_size((3440, 1440), true, 1.0), Some((5160, 2160)));
        assert_eq!(virtual_size((3440, 1440), true, 0.75), Some((6880, 2880)));
        assert_eq!(virtual_size((5120, 1440), true, 1.0), Some((7680, 2160)));
        assert_eq!(virtual_size((2560, 1440), true, 1.0), Some((3840, 2160)));
        assert_eq!(virtual_size((0, 1440), true, 1.0), None);
        assert_eq!(virtual_size((3440, 1440), true, f32::NAN), None);
        assert_eq!(virtual_size((16384, 360), true, 0.5), None);
    }

    /// The layout as it was before the radar kept its shape at the screen
    /// edge: the edge placement took its share from a stage of the output's
    /// own aspect, which filled the whole 16:9 stage and stretched the radar.
    fn viewport_rect_before(
        output: (u32, u32),
        minimap: bool,
        selected_edges: bool,
        selected_scale: f32,
    ) -> Option<(f32, f32, f32, f32)> {
        let scale = if minimap { selected_scale } else { 1.0 };
        let edges = minimap && selected_edges;
        let (stage_width, stage_height) = virtual_size(output, edges, 1.0)?;
        let (width, height) = output;
        let ratio = (height as f32 * stage_width as f32) / (width as f32 * stage_height as f32);
        virtual_size(output, edges, scale)?;
        let left = if edges { 0.0 } else { 1920.0 * (1.0 - ratio) };
        Some((left, 2160.0 * (1.0 - scale), 3840.0 * ratio * scale, 2160.0 * scale))
    }

    const SCALES: [f32; 5] = [0.5, 0.75, 1.0, 1.25, 1.5];
    const WIDE_21_9: [(u32, u32); 3] = [(2560, 1080), (3440, 1440), (5120, 2160)];
    const WIDE_32_9: [(u32, u32); 2] = [(3840, 1080), (5120, 1440)];

    /// On a 16:9 output every draw, the radar's in both placements and at
    /// every scale, gets the very same viewport as before, bit for bit.
    #[test]
    fn a_16_9_output_is_laid_out_exactly_as_before() {
        let bits = |r: Option<(f32, f32, f32, f32)>| {
            r.map(|(l, t, w, h)| [l.to_bits(), t.to_bits(), w.to_bits(), h.to_bits()])
        };
        let outputs = [(1280, 720), (1600, 900), (1920, 1080), (2560, 1440), (3200, 1800)];
        for output in outputs.into_iter().chain([(3840, 2160), (7680, 4320)]) {
            for minimap in [false, true] {
                for edges in [false, true] {
                    for scale in SCALES {
                        let now = viewport_rect(output, minimap, edges, scale);
                        let before = viewport_rect_before(output, minimap, edges, scale);
                        assert!(now.is_some(), "{output:?} {minimap} {edges} {scale}");
                        assert_eq!(
                            bits(now),
                            bits(before),
                            "{output:?} minimap {minimap} edges {edges} scale {scale}",
                        );
                    }
                }
            }
        }
        // That is: the whole stage, scaled from the bottom left for the radar.
        assert_eq!(viewport_rect((2560, 1440), true, true, 1.0), Some((0.0, 0.0, 3840.0, 2160.0)));
        assert_eq!(viewport_rect((2560, 1440), true, true, 0.75), Some((0.0, 540.0, 2880.0, 1620.0)));
        assert_eq!(viewport_rect((1920, 1080), true, false, 1.0), Some((0.0, 0.0, 3840.0, 2160.0)));
    }

    /// Only the radar at the screen edge changes; the rest of the interface,
    /// and the centred radar, are placed as before on every output.
    #[test]
    fn only_the_screen_edge_radar_moves_on_a_wide_output() {
        for output in WIDE_21_9.into_iter().chain(WIDE_32_9) {
            for scale in SCALES {
                for edges in [false, true] {
                    assert_eq!(
                        viewport_rect(output, false, edges, scale),
                        viewport_rect_before(output, false, edges, scale),
                    );
                    assert_eq!(
                        viewport_rect(output, true, false, scale),
                        viewport_rect_before(output, true, false, scale),
                    );
                }
            }
        }
    }

    /// 21:9 and 32:9: at the screen edge the radar has the size and shape it
    /// has centred (16:9 on the screen, as the title drew it), at the left.
    /// Before, it filled the whole stage and was stretched to the output.
    #[test]
    fn the_screen_edge_radar_keeps_its_shape_on_21_9_and_32_9() {
        for output in WIDE_21_9.into_iter().chain(WIDE_32_9) {
            for scale in SCALES {
                let (left, top, width, height) = viewport_rect(output, true, true, scale).unwrap();
                let (_, centred_top, centred_width, centred_height) =
                    viewport_rect(output, true, false, scale).unwrap();
                assert_eq!(left, 0.0, "{output:?} {scale}");
                assert_eq!((top, width, height), (centred_top, centred_width, centred_height));
                // The plane spreads the 3840x2160 stage over the output.
                let on_screen = (width / 3840.0 * output.0 as f32) / (height / 2160.0 * output.1 as f32);
                assert!((on_screen - 16.0 / 9.0).abs() < 1e-4, "{output:?} {scale}: {on_screen}");
                let (_, _, width_before, _) = viewport_rect_before(output, true, true, scale).unwrap();
                assert_eq!(width_before, 3840.0 * scale, "the stretch fixed here");
            }
        }

        let (left, top, width, height) = viewport_rect((3440, 1440), true, true, 1.0).unwrap();
        assert_eq!((left, top, height), (0.0, 0.0, 2160.0));
        assert!((width - 2857.67).abs() < 0.02);
        let (left, top, width, height) = viewport_rect((3440, 1440), true, true, 0.75).unwrap();
        assert_eq!((left, top, height), (0.0, 540.0, 1620.0));
        assert!((width - 2143.26).abs() < 0.02);
        let (left, _, width, _) = viewport_rect((2560, 1080), true, true, 1.0).unwrap();
        assert_eq!(left, 0.0);
        assert!((width - 2880.0).abs() < 0.02);
        let (left, _, width, _) = viewport_rect((5120, 1440), true, true, 1.0).unwrap();
        assert_eq!(left, 0.0);
        assert!((width - 1920.0).abs() < 0.02);
        let (left, _, width, _) = viewport_rect((3840, 1080), true, true, 1.0).unwrap();
        assert_eq!(left, 0.0);
        assert!((width - 1920.0).abs() < 0.02);

        let (left, top, width, height) = viewport_rect((3440, 1440), true, false, 1.0).unwrap();
        assert!((left - 491.16).abs() < 0.02);
        assert_eq!(top, 0.0);
        assert!((width - 2857.67).abs() < 0.02);
        assert_eq!(height, 2160.0);
        assert_eq!(
            viewport_rect((3440, 1440), false, true, 1.0),
            viewport_rect((3440, 1440), false, false, 1.0),
        );
    }

    #[test]
    fn viewport_geometry_covers_portrait_bars_and_changed_output_sizes() {
        let (portrait_left, portrait_top, portrait_width, portrait_height) =
            viewport_rect((1440, 2560), true, true, 1.0).unwrap();
        assert_eq!((portrait_left, portrait_top, portrait_height), (0.0, 0.0, 2160.0));
        assert_eq!(Some(portrait_width), viewport_rect((1440, 2560), true, false, 1.0).map(|r| r.2));

        let (pillarbox_left, _, pillarbox_width, _) =
            viewport_rect((2560, 1080), true, false, 1.0).unwrap();
        assert!((pillarbox_left - 480.0).abs() < 0.02);
        assert!((pillarbox_width - 2880.0).abs() < 0.02);
        let (letterbox_left, _, letterbox_width, _) =
            viewport_rect((2560, 1600), true, false, 1.0).unwrap();
        assert!((letterbox_left + 213.33).abs() < 0.02);
        assert!((letterbox_width - 4266.67).abs() < 0.02);

        let original = viewport_rect((3440, 1440), true, false, 1.0).unwrap();
        let resized = viewport_rect((5120, 1440), true, false, 1.0).unwrap();
        assert_ne!(original, resized);
        assert!((resized.0 - 960.0).abs() < 0.02);
        assert!((resized.2 - 1920.0).abs() < 0.02);
    }
}
