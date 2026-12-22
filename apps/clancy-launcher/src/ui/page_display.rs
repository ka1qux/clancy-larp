//! Graphics' window and picture.

use super::*;

impl App {
    pub(super) fn page_display(&mut self, ui: &mut egui::Ui) {
        head(ui, self.t("grp_window"), true);
        self.picker_card(ui, "window_mode", "window", "window_note", true);
        if self.displays_now().len() > 1 || self.s.get("monitor") != "primary" {
            self.picker_card(ui, "monitor", "monitor", "monitor_note", true);
        }
        self.picker_card(ui, "resolution", "resolution", "resolution_note", true);
        self.toggle_card(ui, "screen_size", "screen", "screen_note", true);
        head(ui, self.t("grp_frame"), false);
        // The cap: the default (30, the game's own since 2.0: `default` kept, the game's to say), 60, or
        // Other, any whole number typed, dragged or stepped one by one.
        let mut rate = play::frame_rate(self.s.get("frame_rate"));
        let before = rate;
        let other = self.rate_other || !RATE_CHOICES.contains(&rate);
        let labels = [self.t("v_rate_default"), "60", self.t("rate_other")];
        let sel = if other { Some(2) } else { RATE_CHOICES.iter().position(|&v| v == rate) };
        let mut picked = None;
        // The cost of the menu's frame rate it writes, where it is one of the menu's steps.
        let cost = self.row_cost("frame_rate");
        card_help(ui, self.t("rate"), Help { note: self.t("rate_note"), more: self.more_of("rate_note"), link: None }, None, |ui| {
            with_cost(ui, cost.as_ref().map(|c| c.words()), |ui| {
                // From the right: the choices, then (on Other) the number between its steps.
                picked = segments(ui, "frame_rate", &labels, sel, f32::INFINITY);
                if other {
                    if button(ui, "+", false, CTL_H, CTL_H).clicked() {
                        rate += 1;
                    }
                    ui.add_sized(vec2(90.0, CTL_H), egui::DragValue::new(&mut rate).range(play::RATE_RANGE).speed(0.25).suffix(" FPS"));
                    if button(ui, "\u{2212}", false, CTL_H, CTL_H).clicked() {
                        rate -= 1;
                    }
                }
                // The rate as this frame's click leaves it, in its bounds as it is kept.
                let now = match picked {
                    Some(i) if i < RATE_CHOICES.len() => RATE_CHOICES[i],
                    _ => rate,
                };
                let now = now.clamp(*play::RATE_RANGE.start(), *play::RATE_RANGE.end());
                cost.as_ref()?.at("frame_rate", &now.to_string())
            });
        });
        // Written only when changed: the default stays `default` (a 30 typed as Other stays 30).
        match picked {
            Some(2) => self.rate_other = true,
            Some(0) => {
                self.rate_other = false;
                self.s.set("frame_rate", "default");
            }
            Some(i) => {
                self.rate_other = false;
                self.s.set("frame_rate", RATE_CHOICES[i].to_string());
            }
            None if rate != before => {
                let rate = rate.clamp(*play::RATE_RANGE.start(), *play::RATE_RANGE.end());
                self.s.set("frame_rate", rate.to_string());
            }
            None => {}
        }
        self.toggle_card(ui, "vsync", "vsync", "vsync_note", true);
        self.toggle_card(ui, "frame_pacing", "pacing", "pacing_note", true);
        self.toggle_card(ui, "hdr", "hdr", "hdr_note", true);
        let mut tenths = (self.s.get("exposure").parse::<f64>().unwrap_or(0.0) * 10.0).round() as i32;
        let lang = self.lang;
        card(ui, self.t("exposure"), self.t("exposure_note"), true, |ui| {
            let v = f64::from(tenths) / 10.0;
            let mut shown = if tenths == 0 { "0.0".to_owned() } else { format!("{v:+.1}") };
            if lang.decimal_comma() {
                shown = shown.replace('.', ",");
            }
            ui.label(RichText::new(shown).font(body()));
            let r = ui.add_sized(vec2(194.0, 32.0), egui::Slider::new(&mut tenths, -20..=20).show_value(false).handle_shape(egui::style::HandleShape::Circle).trailing_fill(true));
            if r.double_clicked() {
                tenths = 0;
            }
        });
        let v = f64::from(tenths) / 10.0;
        self.s.set("exposure", if tenths == 0 { "0".to_owned() } else { format!("{v:.1}") });
        // A standing word, not a state: the section's note (D3).
        self.foot(ui, "live_note");
    }
}

/// The frame rates offered as choices (the first is the default, kept as `default`); any other is
/// Other's number.
const RATE_CHOICES: [u32; 2] = [play::DEFAULT_RATE, 60];
