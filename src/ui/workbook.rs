use std::collections::HashSet;

use eframe::egui::{
    self, Align, Color32, Context, Frame, Layout, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};

use super::{App, Document, bar_frame, theme::SmallIcon};
use crate::workspace::Settings;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum WindowLayout {
    #[default]
    Tabbed,
    Cascade,
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowSwitch {
    Last,
    Next,
    Previous,
}

#[derive(Default)]
pub(super) struct Workbook {
    pub layout: WindowLayout,
    pub previous: Option<u64>,
    minimized: Vec<u64>,
}

impl Workbook {
    pub fn restore(&mut self, document: u64) {
        self.minimized.retain(|&id| id != document);
    }

    pub fn forget(&mut self, document: u64) {
        self.restore(document);
        if self.previous == Some(document) {
            self.previous = None;
        }
    }

    pub fn clear_positions(&mut self) {
        self.minimized.clear();
        self.previous = None;
    }

    pub fn has_minimized(&self) -> bool {
        !self.minimized.is_empty()
    }

    pub fn arrange_icons(&mut self, documents: &[Document]) {
        let minimized: HashSet<_> = self.minimized.iter().copied().collect();
        self.minimized = documents
            .iter()
            .map(|document| document.id)
            .filter(|id| minimized.contains(id))
            .collect();
    }
}

impl App {
    pub(super) fn switch_window(&mut self, direction: WindowSwitch, context: &Context) {
        let previous = self
            .workbook
            .previous
            .and_then(|id| self.documents.iter().position(|doc| doc.id == id));
        let index = window_index(direction, self.active, previous, self.documents.len());
        self.activate_document(index);
        self.document().focus_editor(context);
    }

    pub(super) fn arranged_editor(&mut self, ui: &mut Ui) {
        if self.workbook.has_minimized() {
            self.minimized_worksheets(ui);
        }

        let minimized: HashSet<_> = self.workbook.minimized.iter().copied().collect();
        let visible: Vec<_> = self
            .documents
            .iter()
            .enumerate()
            .filter_map(|(index, document)| (!minimized.contains(&document.id)).then_some(index))
            .collect();
        if visible.is_empty() {
            ui.label("Choose a minimized worksheet to restore it.");
            return;
        }

        let bounds = ui.available_rect_before_wrap();
        let rectangles = window_rectangles(self.workbook.layout, bounds, visible.len());
        ui.allocate_rect(bounds, Sense::hover());
        let active = self.active;
        let mut focused = None;
        let mut action = None;
        let order = visible.iter().enumerate();
        let inactive = order.clone().filter(|(_, index)| **index != active);
        let foreground = order.filter(|(_, index)| **index == active);
        for (position, &index) in inactive.chain(foreground) {
            let rect = rectangles[position];
            if !rect.is_positive() {
                continue;
            }
            let document = &mut self.documents[index];
            let mut inner = ui.new_child(
                UiBuilder::new()
                    .id_salt(("arranged-worksheet", document.id))
                    .max_rect(rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            inner.set_clip_rect(ui.clip_rect().intersect(rect));
            let rendered = worksheet_window(
                &mut inner,
                document,
                &self.preferences.settings,
                active == index,
                rect,
            );
            self.dirty_snapshot |= rendered.edited;
            if rendered.focused {
                focused = Some(index);
            }
            if let Some(command) = rendered.command {
                action = Some((index, command));
            }
        }
        if let Some(index) = focused {
            self.activate_document(index);
        }
        if let Some((index, command)) = action {
            self.window_command(ui, index, command);
        }
    }

    fn minimized_worksheets(&mut self, ui: &mut Ui) {
        let mut restored = None;
        egui::Panel::bottom("minimized-worksheets")
            .resizable(false)
            .frame(bar_frame(ui, 4, 3))
            .show(ui, |ui| {
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for &id in &self.workbook.minimized {
                            if let Some((index, document)) = self
                                .documents
                                .iter()
                                .enumerate()
                                .find(|(_, document)| document.id == id)
                                && ui
                                    .button(document.name())
                                    .on_hover_text("Restore worksheet")
                                    .clicked()
                            {
                                restored = Some(index);
                            }
                        }
                    });
                });
            });
        if let Some(index) = restored {
            self.activate_document(index);
            self.document().focus_editor(ui.ctx());
        }
    }

    fn window_command(&mut self, ui: &Ui, index: usize, command: WindowCommand) {
        match command {
            WindowCommand::Activate => {
                self.activate_document(index);
                self.document().focus_editor(ui.ctx());
            }
            WindowCommand::Maximize => {
                self.workbook.layout = WindowLayout::Tabbed;
                self.activate_document(index);
                self.document().focus_editor(ui.ctx());
            }
            WindowCommand::Minimize => {
                self.workbook.minimized.push(self.documents[index].id);
                if self.active == index
                    && let Some(next) = self
                        .documents
                        .iter()
                        .position(|doc| !self.workbook.minimized.contains(&doc.id))
                {
                    self.activate_document(next);
                    self.document().focus_editor(ui.ctx());
                }
            }
            WindowCommand::Close => self.ask_close(index),
        }
        ui.ctx().request_repaint();
    }
}

enum WindowCommand {
    Activate,
    Maximize,
    Minimize,
    Close,
}

#[derive(Default)]
struct WindowResponse {
    edited: bool,
    focused: bool,
    command: Option<WindowCommand>,
}

fn worksheet_window(
    ui: &mut Ui,
    document: &mut Document,
    settings: &Settings,
    active: bool,
    rect: Rect,
) -> WindowResponse {
    let mut response = WindowResponse::default();
    let border = ui.visuals().widgets.noninteractive.bg_stroke;
    let title_color = if active && !ui.visuals().dark_mode {
        Color32::from_rgb(156, 180, 204)
    } else {
        ui.visuals().widgets.inactive.bg_fill
    };
    Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(Stroke::new(1.0, border.color))
        .show(ui, |ui| {
            ui.set_min_size((rect.size() - vec2(2.0, 2.0)).max(egui::Vec2::ZERO));
            bar_frame(ui, 4, 2).fill(title_color).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let label = if document.sheet.modified {
                        format!("{} *", document.name())
                    } else {
                        document.name().to_owned()
                    };
                    let label = ui.add_sized(
                        [
                            (ui.available_width() - 73.0).max(24.0),
                            ui.spacing().interact_size.y,
                        ],
                        egui::Label::new(label).truncate().sense(Sense::click()),
                    );
                    if label.double_clicked() {
                        response.command = Some(WindowCommand::Maximize);
                    } else if label.clicked() {
                        response.command = Some(WindowCommand::Activate);
                    }
                    if ui.small_button("−").on_hover_text("Minimize").clicked() {
                        response.command = Some(WindowCommand::Minimize);
                    }
                    if SmallIcon::Maximize.button(ui, true) {
                        response.command = Some(WindowCommand::Maximize);
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text("Close worksheet")
                        .clicked()
                    {
                        response.command = Some(WindowCommand::Close);
                    }
                });
            });
            if ui.available_width() >= 50.0 && ui.available_height() >= 34.0 {
                response.edited = document.show_editor(ui, settings, active);
                response.focused = document.editor_focused(ui.ctx());
            }
        });
    response
}

fn window_index(
    direction: WindowSwitch,
    active: usize,
    last: Option<usize>,
    count: usize,
) -> usize {
    let previous = || if active == 0 { count - 1 } else { active - 1 };
    match direction {
        WindowSwitch::Last => last
            .filter(|&index| index != active)
            .unwrap_or_else(previous),
        WindowSwitch::Next => (active + 1) % count,
        WindowSwitch::Previous => previous(),
    }
}

fn window_rectangles(layout: WindowLayout, bounds: Rect, count: usize) -> Vec<Rect> {
    if count == 0 {
        return Vec::new();
    }
    if layout == WindowLayout::Tabbed {
        return vec![bounds];
    }
    if layout == WindowLayout::Cascade {
        let depth = count.saturating_sub(1).max(1) as f32;
        let step = vec2(
            24.0_f32.min(bounds.width() * 0.32 / depth),
            24.0_f32.min(bounds.height() * 0.35 / depth),
        );
        let size = bounds.size() - step * count.saturating_sub(1) as f32;
        return (0..count)
            .map(|index| {
                Rect::from_min_size(bounds.min + step * index as f32, size).intersect(bounds)
            })
            .collect();
    }

    let tracks = (count as f64).sqrt().floor() as usize;
    let horizontal = layout == WindowLayout::Horizontal;
    let mut rectangles = Vec::with_capacity(count);
    for track in 0..tracks {
        let items = count / tracks + usize::from(track < count % tracks);
        for item in 0..items {
            let track_range = (
                track as f32 / tracks as f32,
                (track + 1) as f32 / tracks as f32,
            );
            let item_range = (item as f32 / items as f32, (item + 1) as f32 / items as f32);
            let ((left, right), (top, bottom)) = if horizontal {
                (track_range, item_range)
            } else {
                (item_range, track_range)
            };
            let point = |x, y| {
                pos2(
                    bounds.left() + bounds.width() * x,
                    bounds.top() + bounds.height() * y,
                )
            };
            rectangles
                .push(Rect::from_min_max(point(left, top), point(right, bottom)).intersect(bounds));
        }
    }
    rectangles
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Rect {
        Rect::from_min_size(pos2(36.0, 47.0), vec2(675.0, 438.0))
    }

    #[test]
    fn horizontal_and_vertical_tiles_partition_the_workspace() {
        let area = bounds();
        let horizontal = window_rectangles(WindowLayout::Horizontal, area, 2);
        assert_eq!(horizontal[0].bottom(), horizontal[1].top());
        assert_eq!(horizontal[0].width(), area.width());
        let vertical = window_rectangles(WindowLayout::Vertical, area, 2);
        assert_eq!(vertical[0].right(), vertical[1].left());
        assert_eq!(vertical[0].height(), area.height());
        for layout in [WindowLayout::Horizontal, WindowLayout::Vertical] {
            let seven = window_rectangles(layout, area, 7);
            assert_eq!(seven.len(), 7);
            for (index, tile) in seven.iter().enumerate() {
                assert!(tile.is_positive() && area.contains_rect(*tile));
                assert!(
                    seven[..index]
                        .iter()
                        .all(|other| !tile.intersect(*other).is_positive())
                );
            }
        }
    }

    #[test]
    fn cascade_keeps_each_title_offset_inside_the_workspace() {
        let area = bounds();
        let cascade = window_rectangles(WindowLayout::Cascade, area, 10);
        assert_eq!(cascade.first().map(|rect| rect.min), Some(area.min));
        assert_eq!(cascade.last().map(|rect| rect.max), Some(area.max));
        assert!(
            cascade
                .iter()
                .all(|rect| rect.is_positive() && area.contains_rect(*rect))
        );
        assert!(cascade.windows(2).all(|pair| pair[0].top() < pair[1].top()));
        assert!(cascade[0].intersect(cascade[1]).is_positive());
    }

    #[test]
    fn workspace_switching_wraps_and_uses_the_last_active_document() {
        assert_eq!(window_index(WindowSwitch::Next, 2, None, 3), 0);
        assert_eq!(window_index(WindowSwitch::Previous, 0, None, 3), 2);
        assert_eq!(window_index(WindowSwitch::Last, 2, Some(0), 3), 0);
        assert_eq!(window_index(WindowSwitch::Last, 0, Some(0), 3), 2);
    }

    #[test]
    fn arranged_editors_share_the_worksheet_without_losing_text_or_focus() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.document_mut().sheet.text = "SELECT 1 FROM dual".into();
        app.new_document("SELECT 2 FROM dual".into(), None);
        app.new_document("SELECT 3 FROM dual".into(), None);
        let id = app.documents[1].id;

        for layout in [
            WindowLayout::Cascade,
            WindowLayout::Horizontal,
            WindowLayout::Vertical,
        ] {
            app.workbook.layout = layout;
            app.switch_window(WindowSwitch::Previous, &context);
            let active = app.document().id;
            let raw = egui::RawInput {
                screen_rect: Some(bounds()),
                ..Default::default()
            };
            let mut output = context.run_ui(raw, |ui| app.desktop(ui));
            output.textures_delta.clear();
            assert!(!output.shapes.is_empty());
            assert_eq!(app.document().id, active);
        }

        app.workbook.minimized.push(id);
        app.activate_document(1);
        assert!(!app.workbook.has_minimized());
        assert_eq!(app.document().id, id);
        assert_eq!(app.document().sheet.text, "SELECT 2 FROM dual");
        assert_eq!(app.documents[0].sheet.text, "SELECT 1 FROM dual");
        assert_eq!(app.documents[2].sheet.text, "SELECT 3 FROM dual");
    }
}
