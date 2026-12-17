use crate::ui::theme;
use crate::workspace::grid::{Appearance, Face};
use eframe::egui::{self, Color32, FontFamily, FontId, Ui};

pub(super) fn color(rgb: Option<[u8; 3]>, default: Color32) -> Color32 {
    rgb.map_or(default, |[r, g, b]| Color32::from_rgb(r, g, b))
}

impl Appearance {
    pub(super) fn panel_text(self, mut text: egui::RichText) -> egui::RichText {
        if self == Self::default() {
            return text;
        }
        text = text.font(self.font());
        if self.italic {
            text = text.italics();
        }
        if self.underline {
            text = text.underline();
        }
        text
    }

    pub(super) fn font(self) -> FontId {
        let name = match (self.face, self.bold) {
            (Face::Default | Face::Verdana, false) => theme::GRID_FONT,
            (Face::Default | Face::Verdana, true) => "Grid Verdana Bold",
            (Face::Tahoma, true) => theme::TAB_BOLD,
            (Face::Tahoma, false) => return FontId::proportional(self.pixels()),
            (Face::Courier, true) => theme::SQL_BOLD,
            (Face::Courier, false) => return FontId::monospace(self.pixels()),
            (Face::Consolas, false) => "Grid Consolas",
            (Face::Consolas, true) => "Grid Consolas Bold",
            (Face::Segoe, false) => "Grid Segoe UI",
            (Face::Segoe, true) => "Grid Segoe UI Bold",
            (Face::Sans, false) => "Grid Microsoft Sans Serif",
            (Face::Sans, true) => "Grid Microsoft Sans Serif Bold",
        };
        FontId::new(self.pixels(), FontFamily::Name(name.into()))
    }
    pub(super) fn pixels(self) -> f32 {
        if self.size == 0 {
            11.0
        } else {
            (self.size.clamp(6, 32) as f32 * 4.0 / 3.0).round()
        }
    }
    pub(super) fn text(self, text: &str, ink: Color32) -> egui::RichText {
        let mut label = egui::RichText::new(text).font(self.font()).color(ink);
        if self.italic {
            label = label.italics();
        }
        if self.underline {
            label = label.underline();
        }
        label
    }
    pub(super) fn apply(self, ui: &mut Ui) {
        if self == Self::default() {
            return;
        }
        let style = ui.style_mut();
        style.override_font_id = Some(self.font());
        let v = &mut style.visuals;
        v.override_text_color = Some(color(self.foreground, v.text_color()));
        v.extreme_bg_color = color(self.background, v.extreme_bg_color);
        v.faint_bg_color = color(
            self.alternate,
            self.background
                .map_or(v.faint_bg_color, |_| v.extreme_bg_color),
        );
        v.selection.bg_fill = color(self.selected, v.selection.bg_fill);
        if self.background.is_some() {
            ui.painter().rect_filled(
                ui.available_rect_before_wrap(),
                0.0,
                ui.visuals().extreme_bg_color,
            );
        }
    }
}
