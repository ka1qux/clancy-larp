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
pub(super) fn text_width(ui: &egui::Ui, s: &str, font: FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(s.to_owned(), font, c::TEXT).size().x)
}

/// The keyboard's focus on a control drawn here (`rect`, its corner `radius`): 2 points of
/// FOCUS around it, the corner following. egui's own controls show it by `active.bg_stroke`.
pub(super) fn focus_ring(ui: &egui::Ui, rect: Rect, radius: u8) {
    ui.painter().rect_stroke(rect.expand(2.0), CornerRadius::same(radius.saturating_add(2)), Stroke::new(2.0, c::FOCUS), StrokeKind::Inside);
}

/// A section heading: its name in spaced capitals, with air above. It is noted for the page's
/// "jump to" line ([`jump_bar`]) and scrolled to when that line asked for it.
pub(super) fn head(ui: &mut egui::Ui, s: &str, first: bool) {
    ui.add_space(if first { SP_XS } else { SP_XXL });
    let mut job = egui::text::LayoutJob::default();
    job.append(&s.to_uppercase(), 0.0, egui::TextFormat { font_id: cond(10.0), color: c::SUB, extra_letter_spacing: 0.6, ..Default::default() });
    let r = ui.label(job);
    seek(ui, s, r.rect, true);
    let ctx = ui.ctx();
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<String>>(sections_now()).push(s.to_owned()));
    if ctx.data(|d| d.get_temp::<String>(jump_asked()).is_some_and(|asked| asked == s)) {
        ctx.data_mut(|d| d.remove_temp::<String>(jump_asked()));
        // A little air above it, as it is laid out.
        ui.scroll_to_rect(r.rect.with_min_y(r.rect.top() - SP_LG), Some(Align::Min));
    }
    ui.add_space(SP_SM);
}

/// Where the headings drawn this frame are noted, and the last frame's (what the "jump to"
/// line, drawn before them, can offer), and the heading asked for.
fn sections_now() -> egui::Id {
    egui::Id::unique("sections_now")
}
fn sections_before() -> egui::Id {
    egui::Id::unique("sections_before")
}
fn jump_asked() -> egui::Id {
    egui::Id::unique("jump_asked")
}

/// A new frame of the page: the headings noted in the one before are the ones to jump to.
pub(super) fn next_sections(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        let now = d.remove_temp::<Vec<String>>(sections_now()).unwrap_or_default();
        d.insert_temp(sections_before(), now);
    });
}

/// A page left: its headings are not offered to the next one.
pub(super) fn forget_sections(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove_temp::<Vec<String>>(sections_now());
        d.remove_temp::<Vec<String>>(sections_before());
        d.remove_temp::<String>(jump_asked());
    });
}

/// A line of small links under a long page's title, one to each of its headings (noted in the
/// frame before): a click scrolls to it. `label` is the line's lead ("Jump to"). The links' places.
pub(super) fn jump_bar(ui: &mut egui::Ui, label: &str) -> Vec<Rect> {
    let ctx = ui.ctx().clone();
    // A heading asked for and not found (it went away) is dropped.
    ctx.data_mut(|d| d.remove_temp::<String>(jump_asked()));
    let seen = ctx.data(|d| d.get_temp::<Vec<String>>(sections_before())).unwrap_or_default();
    if seen.is_empty() {
        // The page's first frame: its headings are known after it, so one more is drawn.
        ctx.request_repaint();
        return Vec::new();
    }
    if seen.len() < 2 {
        return Vec::new();
    }
    let mut places = Vec::new();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(SP_XS, 0.0);
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(label).font(small()).color(c::SUB)).extend());
            // The links in a column of their own after the lead, so a second line starts under
            // the first link.
            ui.horizontal_wrapped(|ui| for name in &seen {
                // A link of the height of a small control, its words underlined under the pointer
                // and the keyboard's focus.
                let width = (text_width(ui, name, small()) + SP_MD).ceil();
                let (r, resp) = ui.allocate_exact_size(vec2(width, CTL_H_SM), Sense::click());
                places.push(r);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, name));
                let lit = resp.hovered() || resp.has_focus();
                let words = paint_text(ui, pos2(r.left() + SP_SM, r.center().y), Align2::LEFT_CENTER, name, small(), c::TEXT);
                if lit {
                    ui.painter().hline(words.x_range(), words.bottom(), Stroke::new(1.0, c::TEXT));
                }
                if resp.has_focus() {
                    focus_ring(ui, r, R_SM);
                }
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    ctx.data_mut(|d| d.insert_temp(jump_asked(), name.clone()));
                }
            });
        });
    });
    ui.add_space(SP_SM);
    places
}

/// Where the search sent the player ([`super::search`]): the row (or heading) to scroll to and
/// light as the page draws it, kept until it has been seen and its light is out.
#[derive(Clone, Debug, Default)]
pub(super) struct Goto {
    /// The row's title, or the heading's words.
    pub(super) title: String,
    pub(super) heading: bool,
    /// The heading to go to where the row is not drawn (off on this PC, or hidden).
    pub(super) fallback: Option<String>,
    /// When it was first drawn: the scroll and the light began (the window's clock).
    pub(super) since: Option<f64>,
    /// The frames it was looked for in vain.
    pub(super) misses: u8,
    /// The light fades out (Windows shows animations); else it stays until a key or a click.
    pub(super) fades: bool,
}

pub(super) fn goto_id() -> egui::Id {
    egui::Id::unique("goto")
}

pub(super) fn set_goto(ctx: &egui::Context, goto: Goto) {
    ctx.data_mut(|d| d.insert_temp(goto_id(), goto));
}

pub(super) fn clear_goto(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_temp::<Goto>(goto_id()));
}

/// How long the light on a row the search went to lasts: whole for [`FLASH_HOLD`], then out.
const FLASH_SECS: f32 = 1.2;
const FLASH_HOLD: f32 = 0.8;

/// The rows and headings drawn since a test cleared this, in order (a heading, its words).
#[cfg(test)]
pub(super) fn drawn_id() -> egui::Id {
    egui::Id::unique("drawn")
}

/// A row (or a heading, `heading`) just drawn in `rect`: where the search asked for it
/// ([`Goto`]), the page scrolls to it and a ring of FOCUS lies on it, for 1.2 seconds, fading out
/// (with Windows' animations off: no fade, and the ring stays until a key or a click).
pub(super) fn seek(ui: &egui::Ui, title: &str, rect: Rect, heading: bool) {
    let ctx = ui.ctx();
    #[cfg(test)]
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<(bool, String)>>(drawn_id()).push((heading, title.to_owned())));
    let Some(mut goto) = ctx.data(|d| d.get_temp::<Goto>(goto_id())) else { return };
    if goto.heading != heading || goto.title != title {
        return;
    }
    let now = ctx.input(|i| i.time);
    if goto.since.is_none() {
        goto.since = Some(now);
        goto.fades = ui.style().animation_time > 0.0;
        // A heading a little below the top edge, a row in the middle of the page.
        let (target, align) = if heading { (rect.with_min_y(rect.top() - SP_LG), Align::Min) } else { (rect.expand2(vec2(0.0, SP_SM)), Align::Center) };
        if goto.fades {
            ui.scroll_to_rect(target, Some(align));
        } else {
            ui.scroll_to_rect_animation(target, Some(align), egui::style::ScrollAnimation::none());
        }
        set_goto(ctx, goto.clone());
        ctx.request_repaint();
    }
    let age = (now - goto.since.unwrap_or(now)) as f32;
    let alpha = if goto.fades { flash_alpha(age) } else { 1.0 };
    if alpha > 0.0 {
        let ring = rect.expand2(vec2(SP_SM, if heading { SP_XS } else { 0.0 }));
        ui.painter().rect_stroke(ring, CornerRadius::same(R_MD), Stroke::new(2.0, c::FOCUS.gamma_multiply(alpha)), StrokeKind::Inside);
    }
}

/// The ring's strength `age` seconds in: whole, then fading out to nothing at [`FLASH_SECS`].
fn flash_alpha(age: f32) -> f32 {
    if age < FLASH_HOLD { 1.0 } else { ((FLASH_SECS - age) / (FLASH_SECS - FLASH_HOLD)).clamp(0.0, 1.0) }
}

/// What the window does after drawing a page for the search's [`Goto`]: a row not found after a
/// few frames (a page needs one to know its headings) is looked for as the heading above it, a
/// heading not found is given up; a ring that has faded out is taken away, and a still one at the
/// next key or click.
pub(super) fn after_page(ctx: &egui::Context) {
    let Some(mut goto) = ctx.data(|d| d.get_temp::<Goto>(goto_id())) else { return };
    let Some(since) = goto.since else {
        goto.misses += 1;
        if goto.misses < 3 {
            set_goto(ctx, goto);
        } else if let Some(head) = goto.fallback.take() {
            set_goto(ctx, Goto { title: head, heading: true, misses: 0, ..goto });
        } else {
            clear_goto(ctx);
        }
        ctx.request_repaint();
        return;
    };
    let age = ctx.input(|i| i.time) - since;
    let over = if goto.fades {
        age >= f64::from(FLASH_SECS)
    } else {
        // Not at the frame it began at, nor at the key or click that went there.
        age > 0.0 && ctx.input(|i| i.pointer.any_pressed() || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, repeat: false, .. })))
    };
    if over {
        clear_goto(ctx);
    } else if goto.fades {
        ctx.request_repaint();
    }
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

/// What a row says about itself: a note of one line (about 90 characters), the rest of it in
/// a tip behind an "i" after the title, and a credit's link at the end of the note.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Help<'a> {
    pub note: &'a str,
    pub more: &'a str,
    /// The words of a link and where it goes.
    pub link: Option<(&'a str, &'a str)>,
}

impl<'a> Help<'a> {
    pub(super) fn note(note: &'a str) -> Self {
        Help { note, ..Help::default() }
    }
}

/// A card: the title and its note on the left, the control on the right. Off (`enabled`
/// false), all of it in the dimmed colours.
pub(super) fn card(ui: &mut egui::Ui, title: &str, note: &str, enabled: bool, control: impl FnOnce(&mut egui::Ui)) {
    card_help(ui, title, Help::note(note), (!enabled).then(Why::default), control);
}

/// A card that is off when `why` is given: its title and note dimmed, and under them why, a
/// lock before it, with the link that mends it where there is one. True when that link was
/// clicked. The note may have a tip behind an "i" and a credit's link ([`Help`]).
pub(super) fn card_help(ui: &mut egui::Ui, title: &str, help: Help, why: Option<Why>, control: impl FnOnce(&mut egui::Ui)) -> bool {
    row(ui, title, help, why, false, MIN_WORDS, control)
}

/// A [`card_help`] whose words need `min_words` beside its controls to read well (a note of long
/// lines, as folders' paths): with less, the controls go under them.
pub(super) fn card_help_wide(ui: &mut egui::Ui, title: &str, help: Help, min_words: f32, control: impl FnOnce(&mut egui::Ui)) -> bool {
    row(ui, title, help, None, false, min_words.clamp(MIN_WORDS, NOTE_W), control)
}

/// A card whose control goes under its words, as wide as the row (choices too many for the
/// right column, as the Graphics profiles).
pub(super) fn card_below(ui: &mut egui::Ui, title: &str, note: &str, why: Option<Why>, control: impl FnOnce(&mut egui::Ui)) -> bool {
    row(ui, title, Help::note(note), why, true, MIN_WORDS, control)
}

/// A row that does not apply on this PC (a card it is not for, and nothing of it installed), in
/// one line: a lock, its title and why.
pub(super) fn na_row(ui: &mut egui::Ui, title: &str, why: &str) {
    let r = egui::Frame::new().inner_margin(egui::Margin::symmetric(0, SP_SM as i8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = CTL_H_SM;
            ui.spacing_mut().item_spacing.x = SP_SM;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("\u{E72E}").font(icon(8.5)).color(c::SUB));
                ui.label(RichText::new(title).font(title_font()).color(c::DIM));
                ui.label(RichText::new("\u{00B7}").font(desc()).color(c::DIM));
                ui.add(egui::Label::new(RichText::new(why).font(desc()).color(c::SUB)).wrap());
            });
        });
    });
    let rect = r.response.rect;
    ui.painter().hline(rect.x_range(), rect.bottom() + 0.5, Stroke::new(1.0, c::LINE));
    ui.add_space(1.0);
    seek(ui, title, rect, false);
}

/// The width of a tip's text.
const TIP_W: f32 = 360.0;

/// A small "i" (a hit of 24 points, `line_h` of them in the line it stands in) whose tip says
/// `more`: on the pointer, and for as long as the keyboard has it; Esc puts it away until the
/// pointer or the focus has left. It is a label that the keyboard reaches, not a button: a click
/// does nothing (it does not pin the tip open), and a screen reader reads the tip's words.
pub(super) fn info_tip(ui: &mut egui::Ui, more: &str, line_h: f32) -> egui::Response {
    const HIT: f32 = 24.0;
    let (slot, alloc) = ui.allocate_exact_size(vec2(HIT, line_h), Sense::hover());
    let hit = Rect::from_center_size(slot.center(), vec2(HIT, HIT.max(line_h)));
    let resp = ui.interact(hit, alloc.id.with("tip"), Sense::focusable_noninteractive());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, more));
    let lit = resp.hovered() || resp.has_focus();
    let disc = Rect::from_center_size(slot.center(), vec2(20.0, 20.0));
    if lit {
        ui.painter().circle_filled(disc.center(), 10.0, c::FIELD_HOVER);
    }
    paint_text(ui, disc.center(), Align2::CENTER_CENTER, "\u{E946}", icon(10.5), if lit { c::TEXT } else { c::SUB });
    if resp.has_focus() {
        focus_ring(ui, disc, 10);
    }
    tip_on(ui, resp, lit, more)
}

/// `more` in a tip over `resp` (`lit`: under the pointer or with the keyboard's focus): on the
/// pointer, and for as long as the keyboard has it; Esc puts it away until both have left.
fn tip_on(ui: &egui::Ui, resp: egui::Response, lit: bool, more: &str) -> egui::Response {
    // Esc puts the tip away, for as long as the pointer or the focus stays on it.
    let put_away = resp.id.with("put_away");
    let ctx = ui.ctx().clone();
    let mut away = ctx.data(|d| d.get_temp::<bool>(put_away)).unwrap_or(false);
    if !lit {
        away = false;
        ctx.data_mut(|d| d.remove_temp::<bool>(put_away));
    } else if !away && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        away = true;
        ctx.data_mut(|d| d.insert_temp(put_away, true));
    }
    let tip = |ui: &mut egui::Ui| {
        ui.set_max_width(TIP_W);
        ui.add(egui::Label::new(RichText::new(more).font(desc()).color(c::TEXT)).wrap());
    };
    if away {
        resp
    } else if resp.has_focus() {
        resp.show_tooltip_ui(tip);
        resp
    } else {
        resp.on_hover_cursor(egui::CursorIcon::Help).on_hover_ui(tip)
    }
}

/// A row's title, with the "i" of its tip at its end, in its own line (none where `more` is empty).
pub(super) fn title_line(ui: &mut egui::Ui, title: RichText, more: &str) {
    if more.is_empty() {
        ui.label(title);
        return;
    }
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 0.0;
        ui.spacing_mut().item_spacing.x = SP_XS;
        ui.horizontal(|ui| {
            let t = ui.label(title);
            info_tip(ui, more, t.rect.height());
        });
    });
}

/// How many characters a one-line note runs to (the width of [`NOTE_W`] in the note's font).
pub(super) const NOTE_CHARS: usize = 100;

/// Words whose full stop does not end a sentence (the launcher's languages': "on" and "off" in
/// Polish and Russian, "and so on").
const ABBREVIATIONS: [&str; 12] = ["e.g", "i.e", "vs", "etc", "approx", "wł", "wył", "np", "вкл", "выкл", "т.д", "т.е"];

/// The first sentence of `text` (to its full stop, question or exclamation mark, or to a new
/// line) and what follows it, both trimmed. A full stop does not end it inside a number
/// (`3.7.20`), after an abbreviation (`e.g.`) or one letter, inside a parenthesis still open, or
/// before a word that goes on in lower case or a number (`niv. 1.`, `ca. 75`).
pub(super) fn first_sentence(text: &str) -> (&str, &str) {
    let text = text.trim();
    let mut word_from = 0;
    let mut open = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        let after = i + ch.len_utf8();
        match ch {
            '(' | '（' => open += 1,
            ')' | '）' => open = open.saturating_sub(1),
            _ => {}
        }
        let spaced = chars.peek().is_none_or(|(_, n)| n.is_whitespace());
        let ends = match ch {
            '\n' => true,
            // Inside a parenthesis (`(p. ej. RTX 20)`) nothing ends it.
            _ if open > 0 => false,
            '。' | '！' | '？' => true,
            '!' | '?' => spaced,
            '.' => {
                let word = text[word_from..i].trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
                let short = word.chars().count() == 1 && word.chars().all(char::is_alphabetic);
                // Lower case goes on only after a short word of letters (`ca.`, `niv.`): after a
                // name (`{0}.`) or a parenthesis a file's name in lower case starts a sentence.
                let abbr = word.chars().count() <= 4 && word.chars().all(char::is_alphabetic);
                let goes_on = text[after..]
                    .chars()
                    .find(|c| !c.is_whitespace())
                    .is_some_and(|n| n.is_numeric() || (abbr && n.is_lowercase()));
                spaced && !short && !goes_on && !ABBREVIATIONS.contains(&word.as_str())
            }
            _ => false,
        };
        if ends {
            return (text[..after].trim(), text[after..].trim());
        }
        if ch.is_whitespace() {
            word_from = after;
        }
    }
    (text, "")
}

/// A game option's help (F10's catalogue, which this launcher does not write) as a note: its
/// first sentence, then "takes effect at the next start" (`next_start`), always in sight: after
/// the sentence where that fits the line, else on a line of its own. Where the help had more
/// than that sentence, the whole help is for the tip.
pub(super) fn option_note(help: &str, next_start: Option<&str>) -> (String, String) {
    let (first, rest) = first_sentence(help);
    let note = match next_start {
        Some(next) if first.is_empty() => next.to_owned(),
        Some(next) if first.chars().count() + 1 + next.chars().count() <= NOTE_CHARS => format!("{first} {next}"),
        Some(next) => format!("{first}\n{next}"),
        None => first.to_owned(),
    };
    let more = if rest.is_empty() { String::new() } else { help.trim().to_owned() };
    (note, more)
}

/// Whether a line's controls (their width noted under `id` in the frame before, [`note_side`])
/// leave `need` of the line's width beside them. Not measured yet: side by side. A line put under
/// goes back beside only with [`STACK_SLACK`] more room than it needs, so that a width at the edge
/// does not switch it at every frame.
pub(super) fn side_by_side(ui: &egui::Ui, id: egui::Id, need: f32) -> bool {
    let ctx = ui.ctx();
    let under_id = id.with("under");
    let (side, under) = ctx.data(|d| (d.get_temp::<f32>(id), d.get_temp::<bool>(under_id).unwrap_or(false)));
    let Some(side) = side else { return true };
    let room = ui.available_width() - side;
    let now_under = if under { room < need + STACK_SLACK } else { room < need };
    if now_under != under {
        ctx.data_mut(|d| d.insert_temp(under_id, now_under));
        // Measured again in the other place: one more frame to settle.
        ctx.request_repaint();
    }
    !now_under
}

/// A path's field with buttons of width `bw` after it: in one line where the field keeps
/// [`FIELD_MIN`] beside them, else the buttons under it. The field's answer, and the button
/// clicked (its place in `labels`).
pub(super) fn field_with_buttons(ui: &mut egui::Ui, text: &mut String, labels: &[&str], bw: f32) -> (egui::Response, Option<usize>) {
    let gap = ui.spacing().item_spacing.x;
    let buttons_w = labels.len() as f32 * (bw + gap);
    let mut clicked = None;
    let field = |ui: &mut egui::Ui, w: f32, text: &mut String| {
        ui.add_sized(vec2(w, CTL_H), egui::TextEdit::singleline(text).font(body()).align(Align2::LEFT_CENTER).margin(vec2(10.0, 6.0)))
    };
    let mut buttons = |ui: &mut egui::Ui| {
        for (n, label) in labels.iter().enumerate() {
            if button(ui, label, false, bw, CTL_H).clicked() {
                clicked = Some(n);
            }
        }
    };
    let room = ui.available_width() - buttons_w;
    let edit = if room >= FIELD_MIN {
        ui.horizontal(|ui| {
            let e = field(ui, room, text);
            buttons(ui);
            e
        })
        .inner
    } else {
        let whole = ui.available_width();
        let e = field(ui, whole, text);
        ui.add_space(SP_XS);
        ui.horizontal_wrapped(|ui| buttons(ui));
        e
    };
    (edit, clicked)
}

/// The width a line's controls took, for [`side_by_side`] in the next frame.
pub(super) fn note_side(ui: &egui::Ui, id: egui::Id, width: f32) {
    if width > 0.0 {
        ui.ctx().data_mut(|d| d.insert_temp(id, width));
    }
}

fn row(ui: &mut egui::Ui, title: &str, help: Help, why: Option<Why>, below: bool, min_words: f32, control: impl FnOnce(&mut egui::Ui)) -> bool {
    let enabled = why.is_none();
    let (title_color, note_color) = if enabled { (c::TEXT, c::SUB) } else { (c::DIM, c::DIM) };
    let mut fixed = false;
    let words = |ui: &mut egui::Ui, fixed: &mut bool| {
        ui.vertical(|ui| {
            // A note in lines short enough to read, however wide the window, and never wider
            // than the room the controls on its right leave it (it would run under them).
            ui.set_max_width(ui.available_width().min(NOTE_W));
            ui.spacing_mut().item_spacing.y = SP_XS;
            title_line(ui, RichText::new(title).font(title_font()).color(title_color), help.more);
            note_line(ui, help.note, help.link, note_color);
            if let Some(w) = why.filter(|w| !w.text.is_empty()) {
                *fixed = why_line(ui, w);
            }
        });
    };
    // The controls' width, measured as they are drawn: the next frame decides by it whether they
    // stay beside the words.
    let mut side_w = 0.0;
    let off = |ui: &mut egui::Ui| {
        if !enabled {
            disabled_look(ui.visuals_mut());
        }
        side_w = ui.add_enabled_ui(enabled, control).response.rect.width();
    };
    let side_id = ui.scope_id().with(("row side", title));
    let beside = !below && side_by_side(ui, side_id, min_words + SP_XL);
    // A row of the page: no box, a hairline under it.
    let r = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(0, SP_MD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if beside {
                egui::Sides::new().shrink_left().spacing(SP_XL).show(ui, |ui| words(ui, &mut fixed), off);
            } else {
                words(ui, &mut fixed);
                ui.add_space(SP_SM);
                ui.horizontal_wrapped(off);
            }
        });
    if !below {
        note_side(ui, side_id, side_w);
    }
    let rect = r.response.rect;
    ui.painter().hline(rect.x_range(), rect.bottom() + 0.5, Stroke::new(1.0, c::LINE));
    ui.add_space(1.0);
    seek(ui, title, rect, false);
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

/// A row's note, and a credit's link (its words and where it goes) at the end of it.
fn note_line(ui: &mut egui::Ui, note: &str, link: Option<(&str, &str)>, color: Color32) {
    let Some((words, url)) = link else {
        if !note.is_empty() {
            ui.add(egui::Label::new(RichText::new(note).font(desc()).color(color)).wrap());
        }
        return;
    };
    ui.scope(|ui| {
        ui.visuals_mut().hyperlink_color = c::SUB;
        ui.spacing_mut().item_spacing.x = SP_SM;
        ui.horizontal_wrapped(|ui| {
            if !note.is_empty() {
                ui.add(egui::Label::new(RichText::new(note).font(desc()).color(color)).wrap());
            }
            // The credit is kept whole: where it does not fit after the note, it starts a line.
            if text_width(ui, words, small()) > ui.available_size_before_wrap().x {
                ui.end_row();
            }
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let r = ui.add(egui::Link::new(RichText::new(words).font(small()).color(c::SUB).underline()));
            if r.has_focus() {
                focus_ring(ui, r.rect, R_SM);
            }
            if r.clicked() {
                paths::open(url);
            }
        });
    });
}

/// A page's standing note (how something works, what to keep in mind): plain words under the
/// rows it is about, no box, which is kept for what is true now; with an "i" at its end whose
/// tip says `more` (none where `more` is empty).
pub(super) fn foot_note_more(ui: &mut egui::Ui, s: &str, more: &str) {
    ui.add_space(SP_SM);
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(NOTE_W));
        if more.is_empty() {
            ui.add(egui::Label::new(RichText::new(s).font(desc()).color(c::SUB)).wrap());
        } else {
            let line_h = ui.fonts_mut(|f| f.row_height(&desc()));
            ui.spacing_mut().interact_size.y = 0.0;
            ui.spacing_mut().item_spacing.x = SP_XS;
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Label::new(RichText::new(s).font(desc()).color(c::SUB)).wrap());
                info_tip(ui, more, line_h);
            });
        }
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
    button_said(ui, s, s, primary, min_width, height)
}

/// [`button`] that a screen reader says as `said` (its words and what they are about: "Change:
/// Jump" where many rows have a Change).
pub(super) fn button_said(ui: &mut egui::Ui, s: &str, said: &str, primary: bool, min_width: f32, height: f32) -> egui::Response {
    let enabled = ui.is_enabled();
    let height = if height <= CTL_H_SM { CTL_H_SM } else { CTL_H };
    let font = strong();
    let width = (text_width(ui, s, font.clone()) + 2.0 * ui.spacing().button_padding.x).max(min_width).ceil();
    // Drawn here, so that its colour follows the pointer before it is painted: under it a red
    // button goes darker, keeping its words' contrast.
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, said));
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

/// A key cap (a key's name on a rounded key), clicked to change it; `waiting` lights it. A cap of
/// no key (`known` false) is in SUB, which keeps AA contrast on the field.
pub(super) fn keycap(ui: &mut egui::Ui, s: &str, waiting: bool, known: bool) -> egui::Response {
    keycap_said(ui, s, s, waiting, known)
}

/// [`keycap`] that a screen reader says as `said` (the action and its key: "Jump: Space").
pub(super) fn keycap_said(ui: &mut egui::Ui, s: &str, said: &str, waiting: bool, known: bool) -> egui::Response {
    let font = strong();
    let w = text_width(ui, s, font.clone()).max(30.0) + 22.0;
    let (r, resp) = ui.allocate_exact_size(vec2(w, CTL_H_SM), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), said));
    let p = ui.painter();
    let fill = if resp.hovered() { c::FIELD_HOVER } else { c::FIELD };
    p.rect_filled(r, CornerRadius::same(R_SM), fill);
    // The key's lower edge, as on a real key.
    p.hline(r.left() + 4.0..=r.right() - 4.0, r.bottom() - 0.5, Stroke::new(1.0, c::FIELD_LINE));
    if waiting {
        p.rect_stroke(r, CornerRadius::same(R_SM), Stroke::new(1.5, c::ACCENT), StrokeKind::Inside);
    }
    paint_text(ui, r.center(), Align2::CENTER_CENTER, s, font, if known { c::TEXT } else { c::SUB });
    if resp.has_focus() {
        focus_ring(ui, r, R_SM);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A bar of words with a glyph: a warning (`warn`) on WARN's tint with a WARN edge at its
/// left, or information on the field's colour.
pub(super) fn banner(ui: &mut egui::Ui, s: &str, warn: bool) {
    banner_action(ui, s, warn, None);
}

/// [`banner`] with a button under its words, `action` its label: whether it was clicked.
pub(super) fn banner_action(ui: &mut egui::Ui, s: &str, warn: bool, action: Option<&str>) -> bool {
    let mut clicked = false;
    let r = egui::Frame::new()
        .fill(if warn { c::WARN_BG } else { c::FIELD })
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(egui::Margin { left: 44, right: SP_LG as i8, top: SP_MD as i8, bottom: SP_MD as i8 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(s).font(desc()).color(c::BANNER_TEXT)).wrap());
            if let Some(label) = action {
                ui.add_space(SP_SM);
                clicked = button(ui, label, false, 120.0, CTL_H).clicked();
            }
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
    clicked
}

/// The words of an option's cost ([`cost_shown`]), in the launcher's language: the card's time,
/// its memory, the processor's time and the memory by their short names (the meter's) and in
/// full (the tip's, a screen reader's); the four levels; and the marks.
#[derive(Clone, Copy, Debug)]
pub(super) struct CostWords {
    pub short: [&'static str; 4],
    pub names: [&'static str; 4],
    /// None, low, medium, high.
    pub levels: [&'static str; 4],
    /// `{0}: {1}`: a name and what it is.
    pub pair: &'static str,
    /// `Cost ({0})`, with `measured` or `estimated`.
    pub head: &'static str,
    pub measured: &'static str,
    pub estimated: &'static str,
    /// `Measured: {0}`, the number measured.
    pub measured_note: &'static str,
}

/// An option's cost as its row shows it: the four levels by their short names (the meter), the
/// tip's lines and what a screen reader says.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CostShown {
    pub levels: [options::Level; 4],
    pub short: [&'static str; 4],
    pub tip: String,
    pub said: String,
}

/// `cost` in words: "Cost (estimated)", each resource with its level, the catalogue's text and,
/// where it was measured, the number with "Measured"; then, of `also` (a second option's line:
/// the frame generator chosen), its number with "Measured" alone, where it was measured (its
/// text is that option's generic one).
pub(super) fn cost_shown(w: &CostWords, cost: &options::Cost, also: Option<&options::Cost>) -> CostShown {
    let levels = [cost.gpu, cost.vram, cost.cpu, cost.ram];
    let pairs: Vec<String> = w.names.iter().zip(levels).map(|(&name, level)| fmt(w.pair, &[name, w.levels[level.bars()]])).collect();
    let head = fmt(w.head, &[if cost.measured { w.measured } else { w.estimated }]);
    let measured = |c: &options::Cost| match &c.number {
        Some(n) if c.measured => fmt(w.measured_note, &[n.as_str()]),
        _ => String::new(),
    };
    let mut tip = vec![head.clone(), pairs.join(" \u{00B7} ")];
    let mut said = vec![format!("{head}: {}.", pairs.join(", "))];
    for line in [cost.text.clone(), measured(cost), also.map(measured).unwrap_or_default()] {
        if !line.trim().is_empty() {
            tip.push(line.clone());
            said.push(line);
        }
    }
    CostShown { levels, short: w.short, tip: tip.join("\n"), said: said.join(" ") }
}

/// The cost meter's bars (three a resource, as many lit as its level): their width, the space
/// between them and their heights; the space after a resource's name and between two resources.
const BAR_W: f32 = 3.0;
const BAR_GAP: f32 = 2.0;
const BAR_H: [f32; 3] = [5.0, 8.0, 11.0];
const NAME_GAP: f32 = 4.0;
const PART_GAP: f32 = 10.0;
/// The room around the meter's words and bars, inside its own place: its hover's ground and its
/// focus ring stay in it (and so in the row).
const METER_PAD: egui::Vec2 = vec2(6.0, 3.0);

/// The size of [`cost_meter`] with these short names (its room around them counted).
pub(super) fn cost_meter_size(ui: &egui::Ui, short: &[&str; 4]) -> egui::Vec2 {
    let bars = 3.0 * BAR_W + 2.0 * BAR_GAP;
    let w = short.iter().map(|s| text_width(ui, s, small()) + NAME_GAP + bars).sum::<f32>() + 3.0 * PART_GAP;
    let h = ui.fonts_mut(|f| f.row_height(&small())).max(BAR_H[2] + 2.0);
    vec2(w, h) + 2.0 * METER_PAD
}

/// An option's cost in one line: GPU, VRAM, CPU and RAM by their short names in SUB, each with
/// three rising bars, as many lit (TEXT) as its level; none lit is no cost. Never red: red is
/// for what acts or failed here. The keyboard reaches it and a screen reader reads it in words;
/// its tip (the pointer's or the focus's) has the text and the number measured.
pub(super) fn cost_meter(ui: &mut egui::Ui, shown: &CostShown) -> egui::Response {
    let font = small();
    let size = cost_meter_size(ui, &shown.short);
    let (place, resp) = ui.allocate_exact_size(size, Sense::focusable_noninteractive());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, enabled, &shown.said));
    let lit = resp.hovered() || resp.has_focus();
    // The hover's ground 2 points inside its place, and the focus ring (2 points out of that) on
    // its edge: neither runs past it.
    let around = place.shrink(2.0);
    if lit {
        ui.painter().rect_filled(around, CornerRadius::same(R_SM), c::FIELD_HOVER);
    }
    if resp.has_focus() {
        focus_ring(ui, around, R_SM);
    }
    let rect = place.shrink2(METER_PAD);
    let (name_color, on, off) = if enabled { (c::SUB, c::TEXT, c::FIELD_LINE) } else { (c::DIM, c::DIM, c::LINE) };
    // The bars stand on the line's middle and a half of the tallest below it.
    let floor = rect.center().y + BAR_H[2] / 2.0;
    let mut x = rect.left();
    for (name, level) in shown.short.iter().zip(shown.levels) {
        paint_text(ui, pos2(x, rect.center().y), Align2::LEFT_CENTER, name, font.clone(), name_color);
        x += text_width(ui, name, font.clone()) + NAME_GAP;
        for (n, h) in BAR_H.iter().enumerate() {
            let bar = Rect::from_min_max(pos2(x, floor - h), pos2(x + BAR_W, floor));
            ui.painter().rect_filled(bar, CornerRadius::same(1), if n < level.bars() { on } else { off });
            x += BAR_W + BAR_GAP;
        }
        x += PART_GAP - BAR_GAP;
    }
    tip_on(ui, resp, lit, &shown.tip)
}

/// A row's control (`control`, which gives the cost of the value it has once drawn, a change made
/// in it this frame counted) with the cost's meter under it, on the control's side: measured with
/// it, so that the row puts both under its words where they do not fit beside them. A value with
/// no cost keeps the meter's room, so that the row keeps its height and its place (beside or under
/// the words) whatever is chosen. With no costs (`words` none: `clancy.exe` gives none) the
/// control alone, as it was. The meter's place (or its room's).
pub(super) fn with_cost(ui: &mut egui::Ui, words: Option<CostWords>, control: impl FnOnce(&mut egui::Ui) -> Option<CostShown>) -> Option<Rect> {
    let Some(words) = words else {
        control(ui);
        return None;
    };
    let outer = *ui.layout();
    let spacing = ui.spacing().item_spacing;
    let column = Layout::top_down(if outer.prefer_right_to_left() { Align::Max } else { Align::Min });
    ui.with_layout(column, |ui| {
        // The space between the control and the meter alone: the control keeps the row's own.
        ui.spacing_mut().item_spacing.y = 0.0;
        // The control in its own line as before (from the right beside the words, from the left
        // under them).
        let h = ui.spacing().interact_size.y;
        let shown = ui
            .allocate_ui_with_layout(vec2(ui.available_width(), h), outer, |ui| {
                ui.spacing_mut().item_spacing = spacing;
                control(ui)
            })
            .inner;
        ui.add_space(SP_XS);
        Some(match shown {
            Some(s) => cost_meter(ui, &s).rect,
            None => ui.allocate_exact_size(cost_meter_size(ui, &words.short), Sense::hover()).0,
        })
    })
    .inner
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

    /// UX-4: a note's first sentence is its line; a full stop in a number, after an abbreviation
    /// or after one letter does not end it.
    #[test]
    fn a_note_is_cut_at_its_first_sentence() {
        assert_eq!(first_sentence("Fewer is lighter. Applies at once."), ("Fewer is lighter.", "Applies at once."));
        assert_eq!(first_sentence("  One only  "), ("One only", ""));
        assert_eq!(first_sentence(""), ("", ""));
        // Numbers, abbreviations, one letter and file names do not end it.
        assert_eq!(first_sentence("Use 3.7.20 or 1.5 (e.g. the older). Then more."), ("Use 3.7.20 or 1.5 (e.g. the older).", "Then more."));
        assert_eq!(first_sentence("Option B. is kept. Next"), ("Option B. is kept.", "Next"));
        // A file's name in lower case after a name or a parenthesis starts a sentence.
        assert_eq!(first_sentence("Found in D:\\game. appdata0.rpf is kept."), ("Found in D:\\game.", "appdata0.rpf is kept."));
        assert_eq!(first_sentence("It failed (code 5). play.log says why."), ("It failed (code 5).", "play.log says why."));
        assert_eq!(first_sentence("Renamed to .off.dll now. Done"), ("Renamed to .off.dll now.", "Done"));
        // Questions, exclamations and new lines.
        assert_eq!(first_sentence("Delete it? The next start is slow."), ("Delete it?", "The next start is slow."));
        assert_eq!(first_sentence("Saves in:\n\nD:\\x\n(3 files)"), ("Saves in:", "D:\\x\n(3 files)"));
        // The catalogue's own, in the languages it is written in: "e.g." in a parenthesis, "level 1."
        // and "approx." before a number, never the end of the sentence.
        let cvv = |e_g: &str, tail: &str| format!("VRAM visible by CPU (optional) for NVIDIA GPUs ({e_g} RTX 20 Turing or RTX 30/40/50 on Windows 10 / pre-24H2). {tail}");
        for (e_g, tail) in [("p. ej.", "Desactivado por defecto."), ("ex.", "Désactivé par défaut ; prend effet au prochain démarrage."), ("ad es.", "Disattivato."), ("ör.", "Varsayılan kapalı."), ("z. B.", "Standardmäßig aus."), ("np.", "Domyślnie wyłączone.")] {
            let text = cvv(e_g, tail);
            let (first, rest) = first_sentence(&text);
            assert!(first.ends_with("pre-24H2)."), "{e_g}: {first}");
            assert_eq!(rest, tail);
        }
        let (first, rest) = first_sentence("Échelle de distance pour modèles très lointains, niv. 1.");
        assert_eq!((first, rest), ("Échelle de distance pour modèles très lointains, niv. 1.", ""));
        assert_eq!(first_sentence("Spart pro Stufe ca. 75% VRAM der nahen Texturen (siehe F9-Panel)."), ("Spart pro Stufe ca. 75% VRAM der nahen Texturen (siehe F9-Panel).", ""));
        assert_eq!(first_sentence("Okno bez ramki (wł.) lub okno z ramką (wył.). Alt+Enter też przełącza."), ("Okno bez ramki (wł.) lub okno z ramką (wył.).", "Alt+Enter też przełącza."));
        assert_eq!(first_sentence("窗口以无边框方式铺满（开）。Alt+Enter 也可切换。"), ("窗口以无边框方式铺满（开）。", "Alt+Enter 也可切换。"));
        // A parenthesis never closed holds the rest of the line in it, but a new line ends it.
        assert_eq!(first_sentence("Open (see below. More\nNext"), ("Open (see below. More", "Next"));
        // The launcher's languages: Chinese stops need no space; "off" abbreviated in Polish and Russian.
        assert_eq!(first_sentence("现在下载吗？约 120 MB，仅需一次。"), ("现在下载吗？", "约 120 MB，仅需一次。"));
        assert_eq!(first_sentence("Wył. jest lepsze z G-SYNC. Drugie."), ("Wył. jest lepsze z G-SYNC.", "Drugie."));
        assert_eq!(first_sentence("Выкл. лучше с G-SYNC. Второе."), ("Выкл. лучше с G-SYNC.", "Второе."));
    }

    /// UX-4: F10's help (the catalogue's, not ours to write) shows its first sentence, and when it
    /// takes effect always in sight (beside it, or on a line of its own where it does not fit);
    /// the whole help in the tip where there was more than that sentence.
    #[test]
    fn a_game_options_help_is_one_line_and_the_whole_in_the_tip() {
        let next = Some("Takes effect at the next start.");
        // One sentence, nothing left out: no tip.
        assert_eq!(option_note("Sharper shadows.", None), ("Sharper shadows.".to_owned(), String::new()));
        assert_eq!(option_note("Sharper shadows.", next), ("Sharper shadows. Takes effect at the next start.".to_owned(), String::new()));
        // More than one: the first, the whole in the tip (when it takes effect is in sight, not in it).
        let (note, more) = option_note("Sharper shadows. Costs frames.", None);
        assert_eq!((note.as_str(), more.as_str()), ("Sharper shadows.", "Sharper shadows. Costs frames."));
        let (note, more) = option_note("Sharper shadows. Costs frames.", next);
        assert_eq!(note, "Sharper shadows. Takes effect at the next start.");
        assert_eq!(more, "Sharper shadows. Costs frames.");
        // A first sentence too long for "next start" beside it: that has a line of its own.
        let long = "A".repeat(NOTE_CHARS - 10);
        let (note, more) = option_note(&format!("{long}."), next);
        assert_eq!(note, format!("{long}.\nTakes effect at the next start."));
        assert_eq!(more, "");
        // The catalogue's own: HDR (100 characters in its first sentence), a start option.
        let hdr = "The picture as HDR10 on a display Windows has in HDR mode; the title then makes its own HDR picture. Off is the SDR picture.";
        let (note, more) = option_note(hdr, next);
        assert_eq!(note, "The picture as HDR10 on a display Windows has in HDR mode; the title then makes its own HDR picture.\nTakes effect at the next start.");
        assert_eq!(more, hdr);
        assert_eq!(option_note("", None), (String::new(), String::new()));
        assert_eq!(option_note("", next).0, "Takes effect at the next start.");
    }

    /// A frame of `ctx` drawing `add` with `events`; no window to draw it in.
    fn run(ctx: &egui::Context, events: Vec<egui::Event>, add: impl FnMut(&mut egui::Ui)) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, add);
        out.textures_delta.clear();
    }

    fn tab() -> egui::Event {
        egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
    }

    fn esc() -> egui::Event {
        egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
    }

    /// How many tips (layers of the tooltips' order) were shown by the last frame.
    fn tips_up(ctx: &egui::Context) -> usize {
        ctx.memory(|m| m.layer_ids().filter(|l| l.order == egui::Order::Tooltip && m.areas().visible_last_frame(l)).count())
    }

    /// The "i" is reached by the keyboard, and shows its tip for as long as it has it (the
    /// pointer is not the only way to read it); Esc puts the tip away, and a click does not pin it.
    #[test]
    fn the_i_shows_its_tip_to_the_keyboard() {
        let ctx = egui::Context::default();
        super::super::theme::fonts(&ctx, false);
        let frame = |events: Vec<egui::Event>| {
            run(&ctx, events, |ui| {
                card_help(ui, "Title", Help { note: "A line.", more: "The rest of it.", link: None }, None, |ui| {
                    ui.label("control");
                });
            });
        };
        frame(Vec::new());
        // Focus moves to the first thing that takes it: the "i" (the card's control is a label).
        frame(vec![tab()]);
        frame(Vec::new());
        frame(Vec::new());
        let focused = ctx.memory(|m| m.focused());
        assert!(focused.is_some(), "Tab reached nothing");
        // Its tip is up: a layer of the tooltips' order holds it.
        assert!(tips_up(&ctx) >= 1, "no tip while the \"i\" has the keyboard");
        // Esc: egui lets go of the focus, and the tip goes with it.
        frame(vec![esc()]);
        frame(Vec::new());
        frame(Vec::new());
        assert_eq!(tips_up(&ctx), 0, "the tip stayed after Esc");
    }

    /// Under the pointer the tip comes up after its delay; Esc puts it away while the pointer
    /// stays, and it comes back at the next visit.
    #[test]
    fn esc_puts_away_the_tip_under_the_pointer() {
        let ctx = egui::Context::default();
        super::super::theme::fonts(&ctx, false);
        let place = std::cell::Cell::new(Rect::NOTHING);
        let frame = |events: Vec<egui::Event>| {
            run(&ctx, events, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Title");
                    place.set(info_tip(ui, "The rest of it.", 18.0).rect);
                });
            });
        };
        frame(Vec::new());
        let at = place.get().center();
        frame(vec![egui::Event::PointerMoved(at)]);
        // Its delay (half a second), and a margin.
        for _ in 0..60 {
            frame(Vec::new());
        }
        assert!(tips_up(&ctx) >= 1, "no tip under the pointer");
        frame(vec![esc()]);
        for _ in 0..3 {
            frame(Vec::new());
        }
        assert_eq!(tips_up(&ctx), 0, "the tip stayed after Esc");
        // The pointer leaves and comes back: the tip is allowed again.
        frame(vec![egui::Event::PointerMoved(pos2(850.0, 550.0))]);
        frame(Vec::new());
        frame(vec![egui::Event::PointerMoved(at)]);
        for _ in 0..60 {
            frame(Vec::new());
        }
        assert!(tips_up(&ctx) >= 1, "no tip at the next visit");
    }

    /// A click on the "i" does nothing: it takes no focus, and the tip is not held open by it.
    #[test]
    fn a_click_on_the_i_does_not_pin_its_tip() {
        let ctx = egui::Context::default();
        super::super::theme::fonts(&ctx, false);
        let place = std::cell::Cell::new(Rect::NOTHING);
        let frame = |events: Vec<egui::Event>| {
            run(&ctx, events, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Title");
                    place.set(info_tip(ui, "The rest of it.", 18.0).rect);
                });
            });
        };
        frame(Vec::new());
        let at = place.get().center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![button(true)]);
        frame(vec![button(false)]);
        assert_eq!(ctx.memory(|m| m.focused()), None, "a click gave the \"i\" the focus");
        // The pointer leaves: nothing of the tip is left up.
        let away = pos2(850.0, 550.0);
        frame(vec![egui::Event::PointerMoved(away)]);
        for _ in 0..4 {
            frame(Vec::new());
        }
        assert_eq!(tips_up(&ctx), 0);
    }

    /// 3.5: the headings drawn are offered to the page's "jump to" line the frame after, and a jump
    /// asked for is taken by its heading.
    #[test]
    fn headings_are_noted_and_a_jump_is_taken_by_its_own() {
        let ctx = egui::Context::default();
        super::super::theme::fonts(&ctx, false);
        let page = |ui: &mut egui::Ui| {
            head(ui, "Window and picture", true);
            head(ui, "Frames and light", false);
        };
        run(&ctx, Vec::new(), page);
        next_sections(&ctx);
        let seen = ctx.data(|d| d.get_temp::<Vec<String>>(sections_before())).unwrap_or_default();
        assert_eq!(seen, ["Window and picture", "Frames and light"]);
        // A heading is asked for: only it takes the jump.
        ctx.data_mut(|d| d.insert_temp(jump_asked(), "Frames and light".to_owned()));
        run(&ctx, Vec::new(), |ui| head(ui, "Window and picture", true));
        assert!(ctx.data(|d| d.get_temp::<String>(jump_asked())).is_some());
        run(&ctx, Vec::new(), |ui| head(ui, "Frames and light", false));
        assert!(ctx.data(|d| d.get_temp::<String>(jump_asked())).is_none());
        // A page left: nothing of it is offered, nor asked for.
        ctx.data_mut(|d| d.insert_temp(jump_asked(), "x".to_owned()));
        forget_sections(&ctx);
        assert!(ctx.data(|d| d.get_temp::<Vec<String>>(sections_before())).is_none());
        assert!(ctx.data(|d| d.get_temp::<String>(jump_asked())).is_none());
    }

    /// 3.5: a click on the "jump to" line's link scrolls the page to its heading.
    #[test]
    fn a_click_on_a_jump_link_scrolls_to_its_heading() {
        let ctx = egui::Context::default();
        super::super::theme::fonts(&ctx, false);
        super::super::theme::style(&ctx);
        // Where the second heading is on the screen.
        let (places, second) = (std::cell::RefCell::new(Vec::new()), std::cell::Cell::new(0.0));
        let frame = |events: Vec<egui::Event>| {
            next_sections(&ctx);
            run(&ctx, events, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    *places.borrow_mut() = jump_bar(ui, "Jump to");
                    head(ui, "Window and picture", true);
                    ui.add_space(1200.0);
                    second.set(ui.cursor().top());
                    head(ui, "Frames and light", false);
                    ui.add_space(1200.0);
                });
            });
        };
        frame(Vec::new());
        frame(Vec::new());
        assert_eq!(places.borrow().len(), 2, "a link for each heading");
        assert!(second.get() > 1200.0, "{}", second.get());
        // A click on the second link (moved to, pressed, let go).
        let at = places.borrow()[1].center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![button(true)]);
        frame(vec![button(false)]);
        // The scroll is animated (a third of a second at most): a few dozen frames.
        for _ in 0..60 {
            frame(Vec::new());
        }
        assert!(second.get() < 300.0, "the second heading stayed at {}", second.get());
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

    fn cost_words() -> CostWords {
        CostWords {
            short: ["GPU", "VRAM", "CPU", "RAM"],
            names: ["Card", "Card memory", "Processor", "Memory"],
            levels: ["none", "low", "medium", "high"],
            pair: "{0}: {1}",
            head: "Cost ({0})",
            measured: "measured",
            estimated: "estimated",
            measured_note: "Measured: {0}",
        }
    }

    fn cost(levels: [options::Level; 4], number: Option<&str>, text: &str) -> options::Cost {
        let [gpu, vram, cpu, ram] = levels;
        options::Cost { gpu, vram, cpu, ram, measured: number.is_some(), number: number.map(str::to_owned), text: text.to_owned() }
    }

    /// A cost in words: its levels by name, its text, the number with its mark where it was
    /// measured (never where it was not), and a second option's line by that option's name.
    #[test]
    fn a_cost_is_said_in_words() {
        use options::Level::*;
        let w = cost_words();
        let measured = cost([High, Medium, None, Low], Some("~660 MB of card memory at 1080p."), "The size the picture is drawn at.");
        let shown = cost_shown(&w, &measured, Option::None);
        assert_eq!(shown.levels, [High, Medium, None, Low]);
        assert_eq!(shown.short, ["GPU", "VRAM", "CPU", "RAM"]);
        assert_eq!(shown.tip, "Cost (measured)\nCard: high \u{00B7} Card memory: medium \u{00B7} Processor: none \u{00B7} Memory: low\nThe size the picture is drawn at.\nMeasured: ~660 MB of card memory at 1080p.");
        assert_eq!(shown.said, "Cost (measured): Card: high, Card memory: medium, Processor: none, Memory: low. The size the picture is drawn at. Measured: ~660 MB of card memory at 1080p.");
        let estimated = cost([Medium, Medium, Low, Low], Option::None, "Makes extra pictures.");
        let shown = cost_shown(&w, &estimated, Option::None);
        assert!(shown.tip.starts_with("Cost (estimated)\n") && !shown.tip.contains("Measured"), "{}", shown.tip);
        // The generator chosen, measured: its number alone, not its generic text.
        let generator = cost([Medium, Medium, Low, Low], Some("~119 MB of card memory (AMD card)."), "Which frame generator: see its cost.");
        let shown = cost_shown(&w, &estimated, Some(&generator));
        assert!(shown.tip.ends_with("Makes extra pictures.\nMeasured: ~119 MB of card memory (AMD card)."), "{}", shown.tip);
        assert!(!shown.tip.contains("see its cost") && !shown.said.contains("see its cost"), "{}", shown.tip);
        assert!(shown.tip.starts_with("Cost (estimated)"), "the head is the option's own");
        // One only estimated adds nothing.
        let guessed = cost([Medium, Medium, Low, Low], Option::None, "Which frame generator: see its cost.");
        assert_eq!(cost_shown(&w, &estimated, Some(&guessed)), cost_shown(&w, &estimated, Option::None));
    }

    /// The meter goes under its control, on its side, and with it under the words where the row is
    /// narrow: never over the control nor the words, never out of the row. A value with no cost
    /// keeps its room: the row's height and its place stay.
    #[test]
    fn the_cost_meter_never_runs_into_the_control_nor_the_words() {
        use options::Level::*;
        let ctx = egui::Context::default();
        super::super::theme::fonts(&ctx, false);
        super::super::theme::style(&ctx);
        let shown = cost_shown(&cost_words(), &cost([High, High, Low, None], Option::None, "x"), Option::None);
        let values = ["a", "b"].map(str::to_owned);
        let title = "A title of some length";
        fn painted(shape: &egui::epaint::Shape, text: &str, out: &mut Vec<Rect>) {
            match shape {
                egui::epaint::Shape::Text(t) if t.galley.job.text == text => out.push(t.visual_bounding_rect()),
                egui::epaint::Shape::Vec(shapes) => shapes.iter().for_each(|s| painted(s, text, out)),
                _ => {}
            }
        }
        for width in [900.0, 520.0, 300.0] {
            let (control, meter, row, words) = (std::cell::Cell::new(Rect::NOTHING), std::cell::Cell::new(Option::None), std::cell::Cell::new(Rect::NOTHING), std::cell::RefCell::new(Vec::new()));
            // "a" has a cost, "b" none.
            let mut drawn = Vec::new();
            for value in ["a", "b", "a"] {
                let mut now = value.to_owned();
                // Two frames for the row to settle (beside its words or under them).
                for _ in 0..3 {
                    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 600.0))), ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| {
                        card_help(ui, title, Help::note("A note of what it does."), Option::None, |ui| {
                            meter.set(with_cost(ui, Some(cost_words()), |ui| {
                                picker(ui, "cost row", &values, &values, &mut now, CTL_W);
                                control.set(ui.min_rect());
                                (now == "a").then(|| shown.clone())
                            }));
                        });
                        row.set(ui.min_rect());
                    });
                    words.borrow_mut().clear();
                    out.shapes.iter().for_each(|s| painted(&s.shape, title, &mut words.borrow_mut()));
                    out.textures_delta.clear();
                }
                let (control, meter) = (control.get(), meter.get().expect("a meter or its room"));
                let words = words.borrow()[0];
                assert!(meter.top() >= control.bottom() && !meter.intersects(control), "{width}: {meter:?} over {control:?}");
                assert!(!meter.intersects(words), "{width}: {meter:?} over the title {words:?}");
                assert!(meter.left() >= -0.5 && meter.right() <= width + 0.5, "{width}: {meter:?} out of the row");
                if width < 400.0 {
                    assert!(control.top() > words.bottom(), "{width}: the control under the words");
                } else {
                    assert!(meter.left() > words.right() && (meter.right() - control.right()).abs() < 1.0, "{width}: beside, at the control's right");
                }
                drawn.push((control, meter, row.get()));
            }
            // The value with no cost: the same places, the same height of the row.
            assert!(drawn.windows(2).all(|w| w[0] == w[1]), "{width}: {drawn:?}");
        }
    }

    /// The keyboard reaches the meter, its focus shows, and so does its tip; Esc puts it away.
    #[test]
    fn the_cost_meter_shows_its_tip_to_the_keyboard() {
        use options::Level::*;
        let ctx = egui::Context::default();
        super::super::theme::fonts(&ctx, false);
        let shown = cost_shown(&cost_words(), &cost([Low, Low, None, None], Option::None, "x"), Option::None);
        let place = std::cell::Cell::new(Option::None);
        let draw = |ui: &mut egui::Ui| {
            place.set(with_cost(ui, Some(cost_words()), |ui| {
                ui.label("control");
                Some(shown.clone())
            }));
        };
        let frame = |events: Vec<egui::Event>| run(&ctx, events, draw);
        frame(Vec::new());
        frame(vec![tab()]);
        frame(Vec::new());
        frame(Vec::new());
        assert!(ctx.memory(|m| m.focused()).is_some(), "Tab reached nothing");
        assert!(tips_up(&ctx) >= 1, "no tip while the meter has the keyboard");
        // The focus ring and the hover's ground stay in the meter's place (and so in the row).
        fn painted(shape: &egui::epaint::Shape, out: &mut Vec<Rect>) {
            match shape {
                egui::epaint::Shape::Rect(r) if r.stroke.color == c::FOCUS || r.fill == c::FIELD_HOVER => out.push(r.rect),
                egui::epaint::Shape::Vec(shapes) => shapes.iter().for_each(|s| painted(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, draw);
        let mut lit = Vec::new();
        out.shapes.iter().for_each(|s| painted(&s.shape, &mut lit));
        out.textures_delta.clear();
        let place = place.get().expect("a meter");
        assert_eq!(lit.len(), 2, "its ground and its ring: {lit:?}");
        assert!(lit.iter().all(|r| place.expand(0.01).contains_rect(*r)), "{lit:?} out of {place:?}");
        frame(vec![esc()]);
        frame(Vec::new());
        frame(Vec::new());
        assert_eq!(tips_up(&ctx), 0, "the tip stayed after Esc");
    }
}
