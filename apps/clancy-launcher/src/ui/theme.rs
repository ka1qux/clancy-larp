//! The launcher's look: its colours, fonts and style, and the window's icon.

use std::sync::Arc;

use eframe::egui::{self, CornerRadius, FontFamily, FontId, Stroke, vec2};

pub(super) mod ui_colors {
    //! The brand kit's palette: charcoal and panel greys, paper for text, muted grey for what
    //! is secondary, signal red for what acts (deep red pressed).
    use eframe::egui::Color32;
    pub const BASE: Color32 = Color32::from_rgb(0x0B, 0x0B, 0x0C);
    pub const PAGE: Color32 = Color32::from_rgb(0x15, 0x14, 0x16);
    pub const CARD: Color32 = Color32::from_rgb(0x17, 0x17, 0x19);
    pub const CARD_LINE: Color32 = Color32::from_rgb(0x26, 0x26, 0x2A);
    pub const FIELD: Color32 = Color32::from_rgb(0x20, 0x1F, 0x22);
    pub const FIELD_HOVER: Color32 = Color32::from_rgb(0x2A, 0x29, 0x2D);
    pub const FIELD_DOWN: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1F);
    pub const FIELD_LINE: Color32 = Color32::from_rgb(0x63, 0x62, 0x68);
    pub const FIELD_OFF: Color32 = Color32::from_rgb(0x1D, 0x1D, 0x20);
    pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xE1, 0xD6);
    pub const SUB: Color32 = Color32::from_rgb(0xA3, 0x9E, 0x97);
    pub const DIM: Color32 = Color32::from_rgb(0x77, 0x74, 0x77);
    pub const WHITE: Color32 = Color32::from_rgb(0xFF, 0xFA, 0xF2);
    pub const LINE: Color32 = Color32::from_rgb(0x24, 0x23, 0x26);
    /// The brand's red: PLAY, the mark, what is on or chosen without words on it.
    pub const ACCENT: Color32 = Color32::from_rgb(0xE1, 0x26, 0x2F);
    pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xEE, 0x3F, 0x48);
    pub const ACCENT_DOWN: Color32 = Color32::from_rgb(0x9F, 0x17, 0x20);
    /// Red words on the dark grounds: 5.28:1 on BASE, 4.93:1 on PAGE (the accent has 4.23 and 3.95).
    pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0xF0, 0x44, 0x4C);
    /// The red under small white words (buttons, a chosen segment): WHITE on it 4.97:1 (4.47 on
    /// the accent). PLAY's words are large and keep the accent.
    pub const ACCENT_SMALL: Color32 = Color32::from_rgb(0xD4, 0x22, 0x2B);
    /// ACCENT_SMALL under the pointer: darker, not lighter, so that its words keep their
    /// contrast (WHITE on it 5.65:1; a light veil took it to 4.35).
    pub const ACCENT_SMALL_HOVER: Color32 = Color32::from_rgb(0xC4, 0x1F, 0x28);
    /// What is chosen among others (a segment, a sub-tab): paper, with BASE's words on it (14:1), so
    /// that the red is left to what acts (PLAY, a button that does something) and to what is wrong.
    pub const CHOSEN: Color32 = Color32::from_rgb(0xE8, 0xE1, 0xD6);
    pub const CHOSEN_TEXT: Color32 = Color32::from_rgb(0x15, 0x14, 0x16);
    pub const OFF: Color32 = Color32::from_rgb(0x3A, 0x38, 0x3A);
    pub const FOCUS: Color32 = Color32::from_rgb(0xF0, 0x5A, 0x62);
    pub const GOOD: Color32 = Color32::from_rgb(102, 187, 106);
    pub const WARN: Color32 = Color32::from_rgb(230, 184, 0);
    /// WARN at 8% over whatever is under it: a warning's box.
    pub const WARN_BG: Color32 = Color32::from_rgba_premultiplied(18, 14, 0, 20);
    pub const BAD: Color32 = Color32::from_rgb(0xE1, 0x26, 0x2F);
    /// What lies under a popup, a tip or a dialog: black, 47% (a popup's) and 63% (a dialog's).
    pub const SHADOW: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 120);
    pub const SHADOW_DEEP: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 160);
    /// The window under a dialog: black at 59%.
    pub const BACKDROP: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 150);
    pub const NAV_HOVER: Color32 = Color32::from_rgb(0x16, 0x16, 0x18);
    pub const NAV_SEL: Color32 = Color32::from_rgb(0x1E, 0x1D, 0x20);
    pub const NAV_TEXT: Color32 = Color32::from_rgb(0xBD, 0xB6, 0xAC);
    pub const BANNER_TEXT: Color32 = Color32::from_rgb(0xD8, 0xD1, 0xC6);
    /// Home's block: one flat dark red (no gradient), its red bar at the left.
    pub const HERO: Color32 = Color32::from_rgb(0x26, 0x14, 0x18);
    /// Discord's own blue (its button's glyph and edge under the pointer).
    pub const DISCORD: Color32 = Color32::from_rgb(0x58, 0x65, 0xF2);
    /// The words on a medal (dark on gold, silver and bronze).
    pub const MEDAL_INK: Color32 = Color32::from_rgb(0x1A, 0x18, 0x1B);
    /// The top supporters' medals: gold, silver, bronze.
    pub const MEDAL_GOLD: Color32 = Color32::from_rgb(0xE8, 0xB9, 0x31);
    pub const MEDAL_SILVER: Color32 = Color32::from_rgb(0xB8, 0xC0, 0xCC);
    pub const MEDAL_BRONZE: Color32 = Color32::from_rgb(0xC9, 0x81, 0x4A);
}
pub(super) use ui_colors as c;

/// The width of the column of controls on the right of a row (lists, sliders).
pub(super) const CTL_W: f32 = 260.0;
/// A control's height, and a small one's (key caps, a row's second button).
pub(super) const CTL_H: f32 = 32.0;
pub(super) const CTL_H_SM: f32 = 28.0;
/// The steps of space: 4, 8, 12, 16, 24 and 32 points.
pub(super) const SP_XS: f32 = 4.0;
pub(super) const SP_SM: f32 = 8.0;
pub(super) const SP_MD: f32 = 12.0;
pub(super) const SP_LG: f32 = 16.0;
pub(super) const SP_XL: f32 = 24.0;
pub(super) const SP_XXL: f32 = 32.0;
/// Corners: small (key caps, a segment), medium (fields, buttons, lists), large (panels).
pub(super) const R_SM: u8 = 6;
pub(super) const R_MD: u8 = 8;
pub(super) const R_LG: u8 = 14;
/// The least room a row's words keep beside its controls: with less (a narrow window, a long
/// language, wide buttons), the controls go under the words instead of over them.
pub(super) const MIN_WORDS: f32 = 160.0;
/// The least a path's field keeps beside its buttons; with less, the buttons go under it.
pub(super) const FIELD_MIN: f32 = 220.0;
/// How much more room than it needs a line put under takes before it goes side by side again
/// (a width at the edge would switch it at every frame).
pub(super) const STACK_SLACK: f32 = 40.0;
/// The widest a row's note runs (about 90 characters), however wide the window.
pub(super) const NOTE_W: f32 = 600.0;
/// The widest a page runs (left aligned), so that a row's title and its control stay in one
/// glance on a wide window.
pub(super) const CONTENT_W: f32 = 820.0;
/// The slant of PLAY's cut corners: the mark's C arms' own, rising 163 over 247 (about 33°).
pub(super) const BRAND_SLOPE: f32 = 163.0 / 247.0;
/// The shadow under a list's popup and a tip: close and soft.
pub(super) fn shadow_popup() -> egui::Shadow {
    egui::Shadow { offset: [0, 6], blur: 16, spread: 0, color: c::SHADOW }
}
/// The shadow under a dialog: further down and wider, as it stands higher.
pub(super) fn shadow_dialog() -> egui::Shadow {
    egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: c::SHADOW_DEEP }
}
/// How long a control takes to change (a switch sliding): egui's `animation_time`, the one
/// place to make it 0.
const ANIM: f32 = 0.12;

/// Point sizes of `launcher.ps1` as pixels at 96 DPI (egui scales by the screen's own).
pub(super) fn pt(points: f32) -> f32 {
    points * 96.0 / 72.0
}
// The words' scale, in pixels: four steps a reader tells apart, and nothing between them.
/// A detail: a tag, a count, a key, the facts' line (12).
const SIZE_SMALL: f32 = 12.0;
/// A note under a title, a button's words, a value (13).
const SIZE_NOTE: f32 = 13.0;
/// What is read: a dialog's words, a field, a status row (14).
const SIZE_BODY: f32 = 14.0;
/// A row's or a card's title (16).
const SIZE_TITLE: f32 = 16.0;

pub(super) fn body() -> FontId {
    FontId::new(SIZE_BODY, FontFamily::Proportional)
}
pub(super) fn title_font() -> FontId {
    FontId::new(SIZE_TITLE, FontFamily::Name("semibold".into()))
}
pub(super) fn desc() -> FontId {
    FontId::new(SIZE_NOTE, FontFamily::Proportional)
}
pub(super) fn small() -> FontId {
    FontId::new(SIZE_SMALL, FontFamily::Name("medium".into()))
}
/// A button's words, a label that stands out: the note's size, its weight.
pub(super) fn strong() -> FontId {
    FontId::new(SIZE_NOTE, FontFamily::Name("semibold".into()))
}
/// A slider's value beside it.
pub(super) fn value_font() -> FontId {
    FontId::new(SIZE_NOTE, FontFamily::Name("medium".into()))
}
pub(super) fn cond(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("cond".into()))
}
pub(super) fn head_font(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("head".into()))
}
pub(super) fn icon(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("icons".into()))
}

/// The system fonts the launcher draws with (Segoe UI, Bahnschrift, Segoe's icons), egui's own
/// where one is missing; with `cjk`, Windows' Chinese fonts (Microsoft YaHei, JhengHei) behind
/// them, for the Chinese texts (Segoe UI has no Han characters). Loaded only then: 20 MB and more.
pub fn fonts(ctx: &egui::Context, cjk: bool) {
    let mut defs = egui::FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts");
    // Barlow (SIL Open Font License, assets/fonts/OFL.txt), in the launcher itself; Segoe UI
    // behind it for what Barlow has no letters for (Cyrillic, some symbols).
    for (name, bytes) in [
        ("barlow", &include_bytes!("../../assets/fonts/Barlow-Regular.ttf")[..]),
        ("barlow-medium", &include_bytes!("../../assets/fonts/Barlow-Medium.ttf")[..]),
        ("barlow-semibold", &include_bytes!("../../assets/fonts/Barlow-SemiBold.ttf")[..]),
        ("barlow-bold", &include_bytes!("../../assets/fonts/Barlow-Bold.ttf")[..]),
    ] {
        defs.font_data.insert(name.to_owned(), Arc::new(egui::FontData::from_static(bytes)));
    }
    let mut load = |name: &str, files: &[&str]| -> bool {
        for f in files {
            if let Ok(bytes) = std::fs::read(dir.join(f)) {
                defs.font_data.insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
                return true;
            }
        }
        false
    };
    let ui = load("segoe", &["segoeui.ttf"]);
    let icons = load("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let mut fallback: Vec<String> = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if ui {
        fallback.insert(0, "segoe".to_owned());
    }
    if cjk {
        for (name, files) in [("jhenghei", ["msjh.ttc", "msjh.ttf"]), ("yahei", ["msyh.ttc", "msyh.ttf"])] {
            if load(name, &files) {
                fallback.insert(0, name.to_owned());
            }
        }
    }
    let with = |first: &[&str]| -> Vec<String> { first.iter().map(|s| (*s).to_owned()).chain(fallback.iter().cloned()).collect() };
    defs.families.insert(FontFamily::Proportional, with(&["barlow"]));
    defs.families.insert(FontFamily::Name("semibold".into()), with(&["barlow-semibold"]));
    defs.families.insert(FontFamily::Name("medium".into()), with(&["barlow-medium"]));
    defs.families.insert(FontFamily::Name("cond".into()), with(&["barlow-bold"]));
    defs.families.insert(FontFamily::Name("head".into()), with(&["barlow-semibold"]));
    defs.families.insert(FontFamily::Name("icons".into()), if icons { with(&["icons"]) } else { fallback.clone() });
    ctx.set_fonts(defs);
}

/// The dark style: the window's colours on egui's widgets (text fields, lists, scroll bars).
pub fn style(ctx: &egui::Context) {
    ctx.global_style_mut(|s| {
        let v = &mut s.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = c::PAGE;
        v.window_fill = c::CARD;
        v.extreme_bg_color = c::FIELD;
        v.override_text_color = Some(c::TEXT);
        v.selection.bg_fill = c::ACCENT;
        // A text field's focus, 2 points. White, not FOCUS: egui paints selected text in this
        // colour too, over the accent, where FOCUS would not read (1.40:1).
        v.selection.stroke = Stroke::new(2.0, c::WHITE);
        // Fields (lists, text) outlined at rest, so that their edge shows on the page.
        v.widgets.inactive.weak_bg_fill = c::FIELD;
        v.widgets.inactive.bg_fill = c::FIELD;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, c::FIELD_LINE);
        // A list's arrow and the scroll bars at rest (see `scroll` below).
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, c::SUB);
        v.widgets.inactive.corner_radius = CornerRadius::same(R_MD);
        v.widgets.hovered.weak_bg_fill = c::FIELD_HOVER;
        v.widgets.hovered.bg_fill = c::FIELD_HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, c::FIELD_LINE);
        v.widgets.hovered.fg_stroke = Stroke::new(1.5, c::TEXT);
        v.widgets.hovered.corner_radius = CornerRadius::same(R_MD);
        v.widgets.active.weak_bg_fill = c::FIELD_DOWN;
        v.widgets.active.bg_fill = c::FIELD_DOWN;
        // Pressed, or in focus from the keyboard: the focus ring's colour and width.
        v.widgets.active.bg_stroke = Stroke::new(2.0, c::FOCUS);
        v.widgets.active.corner_radius = CornerRadius::same(R_MD);
        v.widgets.open.weak_bg_fill = c::FIELD;
        v.widgets.open.bg_stroke = Stroke::new(1.0, c::FOCUS);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c::CARD_LINE);
        // Lists' popups and tips: the card's colours, a medium corner, a soft shadow.
        v.window_stroke = Stroke::new(1.0, c::CARD_LINE);
        v.window_corner_radius = CornerRadius::same(R_LG);
        v.menu_corner_radius = CornerRadius::same(R_MD);
        v.popup_shadow = shadow_popup();
        s.spacing.item_spacing = vec2(SP_SM, SP_XS);
        s.spacing.button_padding = vec2(SP_MD, 6.0);
        s.spacing.interact_size = vec2(40.0, CTL_H);
        s.spacing.menu_margin = egui::Margin::same(SP_XS as i8);
        // Scroll bars thin and in sight at rest, so that a long page shows it goes on: the
        // handle in SUB at 40% (about FIELD_LINE on the page), whole under the pointer, wider
        // to grab; the page's last rows fading out over 24 points while there is more below.
        s.spacing.scroll = egui::style::ScrollStyle {
            floating: true,
            bar_width: 10.0,
            floating_width: 6.0,
            floating_allocated_width: 0.0,
            foreground_color: true,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.4,
            interact_background_opacity: 0.7,
            dormant_handle_opacity: 0.4,
            active_handle_opacity: 0.6,
            interact_handle_opacity: 1.0,
            fade: egui::style::ScrollFadeStyle { strength: 0.8, size: SP_XL },
            ..egui::style::ScrollStyle::solid()
        };
        // Windows' animations off: nothing slides (a switch jumps to its place).
        s.animation_time = if crate::system::animations_on() { ANIM } else { 0.0 };
        // Links (a row's way to mend what keeps it off) in the red that reads as words.
        v.hyperlink_color = c::ACCENT_TEXT;
        s.text_styles.insert(egui::TextStyle::Body, body());
        s.text_styles.insert(egui::TextStyle::Button, body());
        s.text_styles.insert(egui::TextStyle::Small, small());
    });
}

/// The window's title bar dark, its caption the header's colour (Windows 10 20H1 and later).
pub(super) fn dark_title_bar() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: a window of this thread; attributes of four bytes.
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                let on: u32 = 1;
                if DwmSetWindowAttribute(hwnd, 20, (&raw const on).cast(), 4) != 0 {
                    DwmSetWindowAttribute(hwnd, 19, (&raw const on).cast(), 4);
                }
                let caption: u32 = 0x000C_0B0B;
                DwmSetWindowAttribute(hwnd, 35, (&raw const caption).cast(), 4);
            }
        }
        1
    }
    // SAFETY: the windows of this thread, each given to `each`.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), 0) };
}

/// The window's icon: the brand kit's app icon, the mark on a charcoal rounded square.
pub fn window_icon() -> egui::IconData {
    const N: usize = 64;
    egui::IconData { rgba: super::brand::icon_rgba(N), width: N as u32, height: N as u32 }
}
