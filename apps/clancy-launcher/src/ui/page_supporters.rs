//! The supporters' page (opened by their card on the side bar): the ways to support the project, then
//! everyone who has.

use super::*;

impl App {
    pub(super) fn page_supporters(&mut self, ui: &mut egui::Ui) {
        let bw = self.buttons_w(ui, &["b_donate", "b_pix_copy", "donate_kofi"]);
        let mut act = "";
        card_help(ui, self.t("t_donate"), self.help_of("t_donate_note", None), None, |ui| {
            // The controls run from the right edge: PIX's page, the PIX code, then Ko-fi's.
            if button(ui, self.t("b_donate"), false, bw, 32.0).on_hover_text(self.t("donate_tip")).clicked() {
                act = "donate";
            }
            if button(ui, self.t("b_pix_copy"), false, bw, 32.0).clicked() {
                act = "pix";
            }
            if button(ui, self.t("donate_kofi"), false, bw, 32.0).on_hover_text(self.t("donate_kofi_tip")).clicked() {
                act = "kofi";
            }
        });
        match act {
            "donate" => paths::open(paths::DONATE_URL),
            "kofi" => paths::open(paths::KOFI_URL),
            "pix" => {
                ui.ctx().copy_text(paths::PIX_CODE.to_owned());
                self.say(self.t("m_pix_copied"), Kind::Info);
            }
            _ => {}
        }
        self.donors_section(ui);
    }

    /// The top supporters, all of them: rank, name and message.
    fn donors_section(&self, ui: &mut egui::Ui) {
        head(ui, self.t("donors_top"), false);
        ui.label(RichText::new(self.t("donors_note")).font(desc()).color(c::SUB));
        ui.add_space(SP_SM);
        if self.donors.0.is_empty() {
            ui.label(RichText::new(self.t("donors_none")).font(desc()).color(c::SUB));
        }
        for (n, d) in self.donors.0.iter().enumerate() {
            // A row: the medal and the name with the message.
            let r = egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 9)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (m, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                    ui.painter().circle_filled(m.center(), 13.0, medal_colour(n));
                    let ink = if n < 3 { c::MEDAL_INK } else { c::TEXT };
                    paint_text(ui, m.center(), Align2::CENTER_CENTER, &(n + 1).to_string(), cond(11.0), ink);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(&d.name).font(title_font()).color(c::TEXT));
                        if !d.message.is_empty() {
                            ui.add(egui::Label::new(RichText::new(format!("\u{201c}{}\u{201d}", d.message)).font(desc()).color(c::SUB)).truncate());
                        }
                    });
                });
            });
            let rect = r.response.rect;
            ui.painter().hline(rect.x_range(), rect.bottom() + 0.5, Stroke::new(1.0, c::LINE));
        }
    }
}
