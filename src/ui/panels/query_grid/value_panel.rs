use super::{Cell, GridEvent, GridView, Id, Point, Ui, cell_popup, egui};

// Bound the work of wrapping a single cell while navigating large results.
const DISPLAY_BYTES: usize = 8 * 1024;

pub(super) struct ValuePanel {
    last_cell: Option<Point>,
    wrap: bool,
}

impl Default for ValuePanel {
    fn default() -> Self {
        Self {
            last_cell: None,
            wrap: true,
        }
    }
}

impl ValuePanel {
    pub(super) fn reset_scroll(&mut self) {
        self.last_cell = None;
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        view: GridView<'_>,
        point: Point,
    ) -> Option<GridEvent> {
        let limit = (ui.available_width() * 0.55).max(1.0);
        egui::Panel::right(id.with("value"))
            .default_size(270.0_f32.min(limit))
            .size_range(155.0_f32.min(limit)..=limit)
            .resizable(true)
            .frame(
                egui::Frame::new()
                    .inner_margin(5)
                    .fill(ui.visuals().extreme_bg_color),
            )
            .show(ui, |ui| {
                crate::ui::theme::panel_scrollbars(ui);
                let Some(cell) = view.cell(point.row, point.column) else {
                    ui.weak("No value selected");
                    return None;
                };
                let meta = view.metadata(point.row, point.column);
                let title = format!("{} · {}", meta.name, meta.data_type);
                ui.add(egui::Label::new(egui::RichText::new(&title).strong()).truncate())
                    .on_hover_text(title);
                if matches!(cell, Cell::DeferredLob(lob) if lob.preview().is_none()) {
                    ui.weak("LOB not loaded");
                    return if ui.small_button("Load preview…").clicked() {
                        cell_popup(view, point)
                    } else {
                        None
                    };
                }

                let mut event = None;
                let mut wrap = self.wrap;
                let complete = matches!(cell, Cell::Text(_) | Cell::Number(_) | Cell::Binary(_));
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Open…").clicked() {
                        event = cell_popup(view, point);
                    }
                    if complete && ui.small_button("Copy value").clicked() {
                        ui.ctx().copy_text(cell.text().to_owned());
                    }
                    ui.checkbox(&mut wrap, "Wrap");
                });
                let text = match cell {
                    Cell::Null => "<null>",
                    Cell::Text(value) if value.is_empty() => "<empty>",
                    _ => cell.text(),
                };
                let visible = display_text(text);
                if matches!(cell, Cell::DeferredLob(_) | Cell::Preview(_)) {
                    ui.weak("Preview only");
                } else if visible.len() < text.len() {
                    ui.weak(format!("Showing {} of {} bytes", visible.len(), text.len()));
                }
                let mut scroll = egui::ScrollArea::new([!wrap, true]).auto_shrink([false, false]);
                if self.last_cell != Some(point) || self.wrap != wrap {
                    scroll = scroll.scroll_offset(egui::Vec2::ZERO);
                }
                self.last_cell = Some(point);
                self.wrap = wrap;
                scroll.show(ui, |ui| {
                    let body =
                        egui::Label::new(egui::RichText::new(visible).monospace()).selectable(true);
                    ui.add(if wrap { body.wrap() } else { body.extend() });
                });
                event
            })
            .inner
    }
}

fn display_text(text: &str) -> &str {
    &text[..text.floor_char_boundary(text.len().min(DISPLAY_BYTES))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_preview_is_bounded_and_open_keeps_text_across_the_64k_boundary() {
        use crate::oracle::{Column, Grid};
        for size in [65_535, 65_536, 65_537] {
            let text = format!(
                "{}🚀{}",
                "x".repeat(DISPLAY_BYTES - 1),
                "á".repeat(size - DISPLAY_BYTES)
            );
            assert_eq!(text.chars().count(), size);
            assert_eq!(display_text(&text).len(), DISPLAY_BYTES - 1);
            let grid = Grid {
                title: String::new(),
                columns: vec![Column {
                    name: "NOTES".into(),
                    data_type: "CLOB".into(),
                }],
                rows: vec![vec![Cell::Text(text.clone())]],
                more: None,
            };
            let view = GridView::new(&grid, false);
            let Some(GridEvent::Cell(_, value)) = cell_popup(view, Point::default()) else {
                panic!("Expected a loaded cell");
            };
            assert_eq!(value, text);
        }
    }
}
