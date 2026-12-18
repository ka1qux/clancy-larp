//! The controls every page draws with: headings, cards, switches, lists, buttons, bars.

use super::*;

/// A time taken as minutes and seconds (`3:07`).
pub(super) fn clock(d: std::time::Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

pub(super) fn paint_text(ui: &egui::Ui, pos: egui::Pos2, anchor: Align2, s: &str, font: FontId, color: Color32) -> Rect {
    ui.painter().text(pos, anchor, s, font, color)
}

/// The width of `s` on one line in `font`.
fn text_width(ui: &egui::Ui, s: &str, font: FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(s.to_owned(), font, c::TEXT).size().x)
}

/// The keyboard's focus on a control drawn here (`rect`, its corner `radius`): 2 points of
/// FOCUS around it, the corner following. egui's own controls show it by `active.bg_stroke`.
pub(super) fn focus_ring(ui: &egui::Ui, rect: Rect, radius: u8) {
    ui.painter().rect_stroke(rect.expand(2.0), CornerRadius::same(radius.saturating_add(2)), Stroke::new(2.0, c::FOCUS), StrokeKind::Inside);
}

/// A section heading: its name in spaced capitals, with air above.
pub(super) fn head(ui: &mut egui::Ui, s: &str, first: bool) {
    ui.add_space(if first { SP_XS } else { SP_XXL });
    let mut job = egui::text::LayoutJob::default();
    job.append(&s.to_uppercase(), 0.0, egui::TextFormat { font_id: cond(10.0), color: c::SUB, extra_letter_spacing: 0.6, ..Default::default() });
    ui.label(job);
    ui.add_space(SP_SM);
}

/// A page's title and what it is for, at its top.
pub(super) fn page_title(ui: &mut egui::Ui, title: &str, sub: &str) {
    ui.label(RichText::new(title).font(cond(22.0)).color(c::TEXT));
    if !sub.is_empty() {
        ui.label(RichText::new(sub).font(desc()).color(c::SUB));
    }
    ui.add_space(SP_LG);
}

/// Why a row is off, in words (a text, not a key), and the words of the link that mends it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Why<'a> {
    pub text: &'a str,
    pub fix: Option<&'a str>,
}

/// A card: the title and its note on the left, the control on the right. Off (`enabled`
/// false), all of it in the dimmed colours.
pub(super) fn card(ui: &mut egui::Ui, title: &str, note: &str, enabled: bool, control: impl FnOnce(&mut egui::Ui)) {
    card_why(ui, title, note, (!enabled).then(Why::default), control);
}

/// A card that is off when `why` is given: its title and note dimmed, and under them why, a
/// lock before it, with the link that mends it where there is one. True when that link was clicked.
pub(super) fn card_why(ui: &mut egui::Ui, title: &str, note: &str, why: Option<Why>, control: impl FnOnce(&mut egui::Ui)) -> bool {
    row(ui, title, note, why, false, control)
}

/// A card whose control goes under its words, as wide as the row (choices too many for the
/// right column, as the Graphics profiles).
pub(super) fn card_below(ui: &mut egui::Ui, title: &str, note: &str, why: Option<Why>, control: impl FnOnce(&mut egui::Ui)) -> bool {
    row(ui, title, note, why, true, control)
}

fn row(ui: &mut egui::Ui, title: &str, note: &str, why: Option<Why>, below: bool, control: impl FnOnce(&mut egui::Ui)) -> bool {
    let enabled = why.is_none();
    let (title_color, note_color) = if enabled { (c::TEXT, c::SUB) } else { (c::DIM, c::DIM) };
    let mut fixed = false;
    let words = |ui: &mut egui::Ui, fixed: &mut bool| {
        ui.vertical(|ui| {
            // A note in lines short enough to read, however wide the window.
            ui.set_max_width(NOTE_W);
            ui.spacing_mut().item_spacing.y = SP_XS;
            ui.label(RichText::new(title).font(title_font()).color(title_color));
            if !note.is_empty() {
                ui.add(egui::Label::new(RichText::new(note).font(desc()).color(note_color)).wrap());
            }
            if let Some(w) = why.filter(|w| !w.text.is_empty()) {
                *fixed = why_line(ui, w);
            }
        });
    };
    let off = |ui: &mut egui::Ui| {
        if !enabled {
            disabled_look(ui.visuals_mut());
        }
        ui.add_enabled_ui(enabled, control);
    };
    // A row of the page: no box, a hairline under it.
    let r = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(0, SP_MD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if below {
                words(ui, &mut fixed);
                ui.add_space(SP_SM);
                ui.horizontal(off);
            } else {
                egui::Sides::new().shrink_left().spacing(SP_XL).show(ui, |ui| words(ui, &mut fixed), off);
            }
        });
    let rect = r.response.rect;
    ui.painter().hline(rect.x_range(), rect.bottom() + 0.5, Stroke::new(1.0, c::LINE));
    ui.add_space(1.0);
    fixed
}

/// Why a row is off: a lock, the words in SUB (they are read, not dimmed), and the link that
/// mends it; true when the link was clicked.
fn why_line(ui: &mut egui::Ui, why: Why) -> bool {
    let mut clicked = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = SP_XS;
        ui.label(RichText::new("\u{E72E}").font(icon(8.5)).color(c::SUB));
        ui.add(egui::Label::new(RichText::new(why.text).font(desc()).color(c::SUB)).wrap());
        if let Some(fix) = why.fix {
            let r = ui.add(egui::Link::new(RichText::new(fix).font(desc()).color(c::ACCENT_TEXT)));
            if r.has_focus() {
                focus_ring(ui, r.rect, R_SM);
            }
            clicked = r.clicked();
        }
    });
    clicked
}

/// A page's standing note (how something works, what to keep in mind): plain words under the
/// rows it is about, no box, which is kept for what is true now.
pub(super) fn foot_note(ui: &mut egui::Ui, s: &str) {
    ui.add_space(SP_SM);
    ui.scope(|ui| {
        ui.set_max_width(NOTE_W);
        ui.add(egui::Label::new(RichText::new(s).font(desc()).color(c::SUB)).wrap());
    });
    ui.add_space(SP_SM);
}

/// A control that is off in its own colours (FIELD_OFF, DIM), in place of egui's fade of the
/// live ones, which would leave it half seen through.
fn disabled_look(v: &mut egui::Visuals) {
    v.disabled_alpha = 1.0;
    v.override_text_color = Some(c::DIM);
    v.selection.bg_fill = c::OFF;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.weak_bg_fill = c::FIELD_OFF;
        w.bg_fill = c::FIELD_OFF;
        w.bg_stroke = Stroke::new(1.0, c::LINE);
        w.fg_stroke.color = c::DIM;
    }
}

/// An on/off switch (44 x 24) whose knob slides over in the theme's animation time; true when
/// it changed. `on` and `off` name its state to screen readers.
pub(super) fn toggle(ui: &mut egui::Ui, value: &mut bool, on: &str, off: &str) -> bool {
    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(vec2(48.0, CTL_H), Sense::click());
    let mut changed = false;
    if resp.clicked() {
        *value = !*value;
        changed = true;
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, *value, if *value { on } else { off }));
    let t = ui.ctx().animate_bool_with_time(resp.id, *value, ui.style().animation_time);
    let sw = Rect::from_center_size(rect.center(), vec2(44.0, 24.0));
    let hover = resp.hovered();
    let p = ui.painter();
    let track = if !enabled {
        c::FIELD_OFF
    } else if hover {
        c::FIELD_HOVER.lerp_to_gamma(c::ACCENT_HOVER, t)
    } else {
        c::FIELD.lerp_to_gamma(c::ACCENT, t)
    };
    p.rect_filled(sw, CornerRadius::same(12), track);
    // Off, the track's edge, as a field's.
    if enabled && t < 1.0 {
        p.rect_stroke(sw, CornerRadius::same(12), Stroke::new(1.0, c::FIELD_LINE.gamma_multiply(1.0 - t)), StrokeKind::Inside);
    }
    let d = 18.0;
    let x = egui::lerp(sw.left() + 3.0 + d / 2.0..=sw.right() - 3.0 - d / 2.0, t);
    let knob = if enabled { c::SUB.lerp_to_gamma(c::WHITE, t) } else { c::DIM };
    p.circle_filled(pos2(x, sw.center().y), d / 2.0, knob);
    if resp.has_focus() {
        focus_ring(ui, sw, 12);
    }
    changed
}

/// The places in `values` of a list that reads as steps of one number: at least four values
/// that are numbers, in order, and at most one that is not (the default, at either end).
/// `None` for any other list (it stays a list of choices).
pub(super) fn slider_steps(values: &[String]) -> Option<Vec<usize>> {
    let numbers: Vec<(usize, f64)> = values.iter().enumerate().filter_map(|(i, v)| step_number(v).map(|n| (i, n))).collect();
    let others = values.len() - numbers.len();
    if numbers.len() < 4 || others > 1 {
        return None;
    }
    let ascending = numbers.windows(2).all(|w| w[0].1 < w[1].1);
    let descending = numbers.windows(2).all(|w| w[0].1 > w[1].1);
    (ascending || descending).then(|| numbers.into_iter().map(|(i, _)| i).collect())
}

/// A step's number: a plain one, or a percentage (`25%`).
fn step_number(value: &str) -> Option<f64> {
    let v = value.trim();
    v.strip_suffix('%').unwrap_or(v).trim().parse::<f64>().ok()
}

/// A slider over the steps `steps` of `values` (from [`slider_steps`]) with the step's label
/// beside it, and a Default button where the list has a value that is no number; true when
/// `current` changed. The label and the slider together are CTL_W wide, the button left of them.
pub(super) fn step_slider(ui: &mut egui::Ui, values: &[String], labels: &[String], steps: &[usize], current: &mut String, default_word: &str) -> bool {
    const DASH: &str = "\u{2014}";
    let default = values.iter().position(|v| step_number(v).is_none());
    let at = steps.iter().position(|&i| values[i] == *current);
    let enabled = ui.is_enabled();
    let mut changed = false;
    // The label's room: its widest, so that the slider stays put as the label changes.
    let font = value_font();
    let label_w = steps.iter().map(|&i| labels[i].as_str()).chain([default_word, DASH]).map(|l| text_width(ui, l, font.clone())).fold(0.0, f32::max).ceil();
    let rail_w = (CTL_W - label_w - ui.spacing().item_spacing.x).max(96.0);
    let default_font = small();
    let default_w = (text_width(ui, default_word, default_font.clone()) + 2.0 * SP_MD).max(64.0).ceil();
    // The row's right side runs right to left: the label, the slider, then Default.
    ui.horizontal(|ui| {
        // At the list's default (no number): the word, not a step.
        let label = at.map_or_else(|| if default.is_some() { default_word.to_owned() } else { DASH.to_owned() }, |a| labels[steps[a]].clone());
        let color = if !enabled {
            c::DIM
        } else if at.is_some() {
            c::TEXT
        } else {
            c::SUB
        };
        ui.allocate_ui_with_layout(vec2(label_w, CTL_H), Layout::right_to_left(Align::Center), |ui| {
            ui.set_min_size(vec2(label_w, CTL_H));
            ui.add(egui::Label::new(RichText::new(label).font(font.clone()).color(color)).wrap_mode(egui::TextWrapMode::Extend));
        });
        let mut idx = at.unwrap_or(steps.len() / 2);
        let r = ui
            .scope(|ui| {
                slider_look(ui.visuals_mut(), enabled);
                ui.spacing_mut().slider_rail_height = 6.0;
                // egui's knob is 2/5 of the slider's height: 18 points across, as the switch's.
                ui.add_sized(
                    vec2(rail_w, 18.0 * 2.5 / 2.0),
                    egui::Slider::new(&mut idx, 0..=steps.len() - 1).show_value(false).handle_shape(egui::style::HandleShape::Circle).trailing_fill(at.is_some()),
                )
            })
            .inner;
        if r.has_focus() {
            // Around the knob, the part the arrow keys move (egui's knob: a radius of 2/5 of the
            // height, its centre running between the rail's ends less that radius).
            let radius = r.rect.height() / 2.5;
            let t = if steps.len() > 1 { idx as f32 / (steps.len() - 1) as f32 } else { 0.0 };
            let x = egui::lerp(r.rect.left() + radius..=r.rect.right() - radius, t);
            ui.painter().circle_stroke(pos2(x, r.rect.center().y), radius + 3.0, Stroke::new(2.0, c::FOCUS));
        }
        if r.changed() && values[steps[idx]] != *current {
            *current = values[steps[idx]].clone();
            changed = true;
        }
        // Back to the default: a small button while a step is chosen; its place kept otherwise,
        // so that the slider does not move.
        if let Some(d) = default {
            if at.is_some() {
                let b = egui::Button::new(RichText::new(default_word).font(default_font).color(if enabled { c::SUB } else { c::DIM }))
                    .fill(if enabled { c::FIELD } else { c::FIELD_OFF })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(R_MD))
                    .min_size(vec2(default_w, CTL_H_SM));
                let b = ui.add(b);
                if b.has_focus() {
                    focus_ring(ui, b.rect, R_MD);
                }
                if b.clicked() {
                    *current = values[d].clone();
                    changed = true;
                }
            } else {
                ui.add_space(default_w);
            }
        }
    });
    changed
}

/// A slider in the theme's colours: a FIELD_LINE rail, red up to the knob, the knob ringed in
/// TEXT at rest and filled under the pointer (egui paints the rail and the resting knob both
/// in `inactive.bg_fill`).
fn slider_look(v: &mut egui::Visuals, enabled: bool) {
    v.widgets.inactive.bg_fill = if enabled { c::FIELD_LINE } else { c::FIELD_OFF };
    v.widgets.inactive.fg_stroke = Stroke::new(2.0, if enabled { c::TEXT } else { c::DIM });
    v.widgets.hovered.bg_fill = c::TEXT;
    v.widgets.hovered.fg_stroke = Stroke::new(2.0, c::TEXT);
    v.widgets.active.bg_fill = c::WHITE;
    v.widgets.active.fg_stroke = Stroke::new(2.0, c::WHITE);
    v.selection.bg_fill = if enabled { c::ACCENT } else { c::OFF };
}

/// A list of choices, CTL_W wide (or `width`, if wider); true when it changed.
pub(super) fn picker(ui: &mut egui::Ui, id: &str, values: &[String], labels: &[String], current: &mut String, width: f32) -> bool {
    // Two or three short choices: a segmented control, every choice in sight.
    if (2..=3).contains(&labels.len()) && labels.iter().all(|l| l.chars().count() <= 16) {
        return segmented(ui, id, values, labels, current);
    }
    let index = values.iter().position(|v| v == current).unwrap_or(0);
    let shown = labels.get(index).cloned().unwrap_or_default();
    let mut picked = index;
    egui::ComboBox::from_id_salt(id)
        .width(width.max(CTL_W))
        .height(400.0)
        .icon(|ui, rect, visuals, open| chevron(ui, rect, visuals.fg_stroke.color, open))
        .selected_text(RichText::new(shown).font(body()))
        .show_ui(ui, |ui| {
            list_look(ui.visuals_mut());
            for (i, l) in labels.iter().enumerate() {
                let r = ui.selectable_value(&mut picked, i, RichText::new(l).font(body()));
                // The chosen one: a red mark at its left.
                if picked == i {
                    let mark = Rect::from_min_size(pos2(r.rect.left(), r.rect.top() + 6.0), vec2(2.0, r.rect.height() - 12.0));
                    ui.painter().rect_filled(mark, CornerRadius::same(1), c::ACCENT);
                }
            }
        });
    if (picked != index || values.get(index) != Some(current)) && picked < values.len() {
        *current = values[picked].clone();
        return true;
    }
    false
}

/// A list's arrow: a chevron down, up while the list is open.
pub(super) fn chevron(ui: &egui::Ui, rect: Rect, color: Color32, open: bool) {
    let m = rect.center();
    let (w, h) = (rect.width() * 0.3, rect.width() * 0.15);
    let h = if open { -h } else { h };
    ui.painter().add(egui::Shape::line(vec![pos2(m.x - w, m.y - h), pos2(m.x, m.y + h), pos2(m.x + w, m.y - h)], Stroke::new(1.5, color)));
}

/// A list's choices: the chosen one on FIELD_HOVER (its red mark drawn by [`picker`]), not on
/// the accent; no outline but the keyboard's focus; small corners.
fn list_look(v: &mut egui::Visuals) {
    v.selection.bg_fill = c::FIELD_HOVER;
    v.selection.stroke = Stroke::new(1.0, c::TEXT);
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.corner_radius = CornerRadius::same(R_SM);
    }
}

/// Choices side by side in one pill, the chosen one in red; true when it changed.
/// `id` is the row's own on its page: the rows of a page share a scope, and of two controls with
/// the same id a click on one is a click on both.
fn segmented(ui: &mut egui::Ui, id: &str, values: &[String], labels: &[String], current: &mut String) -> bool {
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let sel = values.iter().position(|v| v == current);
    match segments(ui, id, &labels, sel, f32::INFINITY) {
        Some(i) if i < values.len() => {
            *current = values[i].clone();
            true
        }
        _ => false,
    }
}

/// The rows `widths` (each choice's) fall into, at most `max_w` wide (a pill's inset counted):
/// each row the choices' range. A choice wider than `max_w` has a row of its own.
pub(super) fn segment_rows(widths: &[f32], inset: f32, max_w: f32) -> Vec<std::ops::Range<usize>> {
    let mut rows = Vec::new();
    let (mut start, mut w) = (0, 2.0 * inset);
    for (i, &each) in widths.iter().enumerate() {
        if i > start && w + each > max_w {
            rows.push(start..i);
            (start, w) = (i, 2.0 * inset);
        }
        w += each;
    }
    if start < widths.len() {
        rows.push(start..widths.len());
    }
    rows
}

/// Any number of choices in pills, side by side while they fit in `max_w` and on more rows
/// beyond: the chosen one (`sel`, maybe none) in red, the others in the field's colours. The
/// choice clicked, if it is not the chosen one.
pub(super) fn segments(ui: &mut egui::Ui, id: &str, labels: &[&str], sel: Option<usize>, max_w: f32) -> Option<usize> {
    // A pill CTL_H tall, its choices CTL_H_SM, as much space around them.
    const INSET: f32 = (CTL_H - CTL_H_SM) / 2.0;
    let font = strong();
    let enabled = ui.is_enabled();
    let widths: Vec<f32> = labels.iter().map(|l| text_width(ui, l, font.clone()) + SP_XL).collect();
    // A finite width is also kept inside the room there is (never under CTL_W).
    let limit = if max_w.is_finite() { max_w.min(ui.available_width().max(CTL_W)) } else { max_w };
    let rows = segment_rows(&widths, INSET, limit);
    let row_w = |r: &std::ops::Range<usize>| widths[r.clone()].iter().sum::<f32>() + 2.0 * INSET;
    let total = vec2(rows.iter().map(row_w).fold(0.0, f32::max), rows.len() as f32 * CTL_H + rows.len().saturating_sub(1) as f32 * SP_XS);
    let (rect, _) = ui.allocate_exact_size(total, Sense::hover());
    let (fill, edge) = if enabled { (c::FIELD, c::FIELD_LINE) } else { (c::FIELD_OFF, c::LINE) };
    let mut clicked = None;
    for (n, range) in rows.iter().enumerate() {
        let top = rect.top() + n as f32 * (CTL_H + SP_XS);
        let pill = Rect::from_min_size(pos2(rect.left(), top), vec2(row_w(range), CTL_H));
        ui.painter().rect(pill, CornerRadius::same(R_MD), fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        let mut x = pill.left() + INSET;
        for i in range.clone() {
            let (label, w) = (labels[i], widths[i]);
            let r = Rect::from_min_size(pos2(x, top + INSET), vec2(w, CTL_H_SM));
            let resp = ui.interact(r, ui.scope_id().with(("seg", id, i)), Sense::click());
            let on = sel == Some(i);
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, on, label));
            if on {
                ui.painter().rect_filled(r, CornerRadius::same(R_SM), if enabled { c::ACCENT_SMALL } else { c::OFF });
            } else if resp.hovered() && enabled {
                ui.painter().rect_filled(r, CornerRadius::same(R_SM), c::FIELD_HOVER);
            }
            let color = if !enabled {
                c::DIM
            } else if on {
                c::WHITE
            } else {
                c::SUB
            };
            paint_text(ui, r.center(), Align2::CENTER_CENTER, label, font.clone(), color);
            if resp.has_focus() {
                focus_ring(ui, r, R_SM);
            }
            if resp.clicked() && !on && enabled {
                clicked = Some(i);
            }
            x += w;
        }
    }
    clicked
}

/// A button: the accent's (`primary`) or the fields' colours, words in the same font either
/// way. Its height is one of the two controls' heights: CTL_H_SM for a `height` up to it,
/// CTL_H for any taller.
pub(super) fn button(ui: &mut egui::Ui, s: &str, primary: bool, min_width: f32, height: f32) -> egui::Response {
    let enabled = ui.is_enabled();
    let height = if height <= CTL_H_SM { CTL_H_SM } else { CTL_H };
    let font = strong();
    let width = (text_width(ui, s, font.clone()) + 2.0 * ui.spacing().button_padding.x).max(min_width).ceil();
    // Drawn here, so that its colour follows the pointer before it is painted: under it a red
    // button goes darker, keeping its words' contrast.
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, s));
    let (down, hover) = (resp.is_pointer_button_down_on(), resp.hovered());
    let (fill, color) = match (primary, enabled) {
        (true, true) if down => (c::ACCENT_DOWN, c::WHITE),
        (true, true) if hover => (c::ACCENT_SMALL_HOVER, c::WHITE),
        (true, true) => (c::ACCENT_SMALL, c::WHITE),
        (true, false) => (c::OFF, c::DIM),
        (false, true) if down => (c::FIELD_DOWN, c::TEXT),
        (false, true) if hover => (c::FIELD_HOVER, c::TEXT),
        (false, true) => (c::FIELD, c::TEXT),
        (false, false) => (c::FIELD_OFF, c::DIM),
    };
    ui.painter().rect_filled(rect, CornerRadius::same(R_MD), fill);
    paint_text(ui, rect.center(), Align2::CENTER_CENTER, s, font, color);
    if resp.has_focus() {
        focus_ring(ui, rect, R_MD);
    }
    resp
}

/// PLAY's outline in `rect`: its top left and bottom right corners cut at the slant of the
/// mark's C arms ([`BRAND_SLOPE`]), `cut` points across; clockwise from the top edge's start.
pub(super) fn play_shape(rect: Rect, cut: f32) -> Vec<egui::Pos2> {
    let rise = cut * BRAND_SLOPE;
    vec![
        pos2(rect.left() + cut, rect.top()),
        pos2(rect.right(), rect.top()),
        pos2(rect.right(), rect.bottom() - rise),
        pos2(rect.right() - cut, rect.bottom()),
        pos2(rect.left(), rect.bottom()),
        pos2(rect.left(), rect.top() + rise),
    ]
}

/// How far a task is, from its progress words: `12 / 80 MB` gives 0.15; `None` without both
/// numbers (the bar then waits).
pub(super) fn progress_fraction(s: &str) -> Option<f32> {
    let (before, after) = s.rsplit_once(" / ")?;
    let done: f32 = before.rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    let total: f32 = after.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    (total > 0.0).then(|| (done / total).clamp(0.0, 1.0))
}

/// The medal of the `n`th supporter (from 0): gold, silver, bronze, then the plain field.
pub(super) fn medal_colour(n: usize) -> Color32 {
    match n {
        0 => c::MEDAL_GOLD,
        1 => c::MEDAL_SILVER,
        2 => c::MEDAL_BRONZE,
        _ => c::FIELD_HOVER,
    }
}

/// A key cap (a key's name on a rounded key), clicked to change it; `waiting` lights it.
pub(super) fn keycap(ui: &mut egui::Ui, s: &str, waiting: bool, known: bool) -> egui::Response {
    let font = strong();
    let w = text_width(ui, s, font.clone()).max(30.0) + 22.0;
    let (r, resp) = ui.allocate_exact_size(vec2(w, CTL_H_SM), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), s));
    let p = ui.painter();
    let fill = if resp.hovered() { c::FIELD_HOVER } else { c::FIELD };
    p.rect_filled(r, CornerRadius::same(R_SM), fill);
    // The key's lower edge, as on a real key.
    p.hline(r.left() + 4.0..=r.right() - 4.0, r.bottom() - 0.5, Stroke::new(1.0, c::FIELD_LINE));
    if waiting {
        p.rect_stroke(r, CornerRadius::same(R_SM), Stroke::new(1.5, c::ACCENT), StrokeKind::Inside);
    }
    paint_text(ui, r.center(), Align2::CENTER_CENTER, s, font, if known { c::TEXT } else { c::DIM });
    if resp.has_focus() {
        focus_ring(ui, r, R_SM);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A bar of words with a glyph: a warning (`warn`) on WARN's tint with a WARN edge at its
/// left, or information on the field's colour.
pub(super) fn banner(ui: &mut egui::Ui, s: &str, warn: bool) {
    let r = egui::Frame::new()
        .fill(if warn { c::WARN_BG } else { c::FIELD })
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(egui::Margin { left: 44, right: SP_LG as i8, top: SP_MD as i8, bottom: SP_MD as i8 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(s).font(desc()).color(c::BANNER_TEXT)).wrap());
        })
        .response
        .rect;
    if warn {
        // The bar's own rounded shape cut to its first 3 points, so that the edge follows the corners.
        let edge = Rect::from_min_max(r.min, pos2(r.left() + 3.0, r.bottom()));
        ui.painter().with_clip_rect(edge).rect_filled(r, CornerRadius::same(R_MD), c::WARN);
    }
    paint_text(ui, pos2(r.left() + 24.0, r.center().y), Align2::CENTER_CENTER, if warn { "\u{E7BA}" } else { "\u{E946}" }, icon(11.0), if warn { c::WARN } else { c::SUB });
    ui.add_space(SP_SM);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D2: PLAY's corners are cut at the mark's own slant (the C's arms, about 33°), and its
    /// outline stays convex (one polygon, no repaint).
    #[test]
    fn plays_corners_are_cut_at_the_marks_slant() {
        let r = Rect::from_min_size(pos2(100.0, 50.0), vec2(180.0, 46.0));
        let p = play_shape(r, 16.0);
        assert_eq!(p.len(), 6);
        let angle = |a: egui::Pos2, b: egui::Pos2| ((b.y - a.y).abs() / (b.x - a.x).abs()).atan().to_degrees();
        // The top left cut, rising to the right as the C's top arm (163 up over 247 across).
        assert!((angle(p[5], p[0]) - 33.42).abs() < 0.05, "{}", angle(p[5], p[0]));
        assert!((angle(p[2], p[3]) - angle(p[5], p[0])).abs() < 1e-3);
        assert!((BRAND_SLOPE.atan().to_degrees() - (163.0f32 / 247.0).atan().to_degrees()).abs() < 1e-4);
        // The other two corners square, inside the button's rect.
        assert_eq!(p[1], r.right_top());
        assert_eq!(p[4], r.left_bottom());
        assert!(p.iter().all(|q| r.expand(0.01).contains(*q)));
        // Convex, clockwise (y down): every turn the same way.
        let turns: Vec<f32> = (0..6).map(|i| {
            let (a, b, c) = (p[i], p[(i + 1) % 6], p[(i + 2) % 6]);
            (b - a).x * (c - b).y - (b - a).y * (c - b).x
        }).collect();
        assert!(turns.iter().all(|t| *t > 0.0), "{turns:?}");
    }

    #[test]
    fn many_choices_fall_into_rows_that_fit() {
        // Five profiles of 80: two rows in 300 (with the pill's 2 + 2), one in a wide room.
        assert_eq!(segment_rows(&[80.0; 5], 2.0, 300.0), vec![0..3, 3..5]);
        assert_eq!(segment_rows(&[80.0; 5], 2.0, f32::INFINITY), vec![0..5]);
        // A choice wider than the room: a row of its own, never an empty one.
        assert_eq!(segment_rows(&[400.0, 50.0], 2.0, 300.0), vec![0..1, 1..2]);
        assert!(segment_rows(&[], 2.0, 300.0).is_empty());
    }

    #[test]
    fn a_tasks_progress_words_give_its_bar() {
        assert_eq!(progress_fraction("Agility SDK: 20 / 80 MB"), Some(0.25));
        assert_eq!(progress_fraction("DLSS: 80 / 80 MB"), Some(1.0));
        // No total (a download of unknown size) or none at all: no bar to fill.
        assert_eq!(progress_fraction("FSR: 12 MB"), None);
        assert_eq!(progress_fraction(""), None);
        assert_eq!(progress_fraction("x: 1 / 0 MB"), None);
    }

    /// A click on one row's choice is that row's alone, though the other rows of the page have
    /// the same choices.
    #[test]
    fn a_click_on_one_rows_choice_leaves_the_others() {
        let values = ["default", "off", "on"].map(str::to_owned);
        let keys = ["vignette", "film_grain", "lens_flares"];
        let ctx = egui::Context::default();
        super::super::theme::fonts(&ctx, false);
        let mut at = Vec::new();
        let frame = |events: Vec<egui::Event>, now: &mut [String; 3], at: &mut Vec<Rect>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
                events,
                ..Default::default()
            };
            at.clear();
            let mut out = ctx.run_ui(input, |ui| {
                for (key, now) in keys.iter().zip(now.iter_mut()) {
                    card(ui, key, "", true, |ui| {
                        picker(ui, key, &values, &values, now, 250.0);
                        at.push(ui.min_rect());
                    });
                }
            });
            // No window to draw it in.
            out.textures_delta.clear();
        };
        let mut after = Vec::new();
        for row in 0..keys.len() {
            let mut now = keys.map(|_| "default".to_owned());
            frame(Vec::new(), &mut now, &mut at);
            frame(Vec::new(), &mut now, &mut at);
            // The middle of the row's control: its second choice, "off".
            let there = at[row].center();
            let button = |pressed| egui::Event::PointerButton { pos: there, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![egui::Event::PointerMoved(there)], &mut now, &mut at);
            frame(vec![button(true)], &mut now, &mut at);
            frame(vec![button(false)], &mut now, &mut at);
            after.push(now.join(" "));
        }
        assert_eq!(after, ["off default default", "default off default", "default default off"]);
    }
}
