use eframe::egui::{self, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::ui::{App, bar_frame, open_files};

const HEIGHT: f32 = 22.0;
const SHOULDER: f32 = 9.0;

impl App {
    pub(super) fn worksheet_tabs(&mut self, ui: &mut Ui) {
        let active = self.active;
        let document_id = self.documents[active].id;
        let visible_id = ui.make_persistent_id("visible-worksheet-tab");
        let follow_active = ui.data_mut(|data| {
            let previous = data.get_temp::<u64>(visible_id);
            data.insert_temp(visible_id, document_id);
            previous != Some(document_id)
        });
        let mut select = None;
        let mut close = None;
        let mut command = None;
        bar_frame(ui, 3, 0).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let left = ui.cursor().left_top();
            ui.painter().hline(
                left.x..=left.x + ui.available_width(),
                left.y + HEIGHT,
                ui.visuals().widgets.inactive.bg_stroke,
            );
            egui::ScrollArea::horizontal()
                .id_salt("worksheet-tabs-scroll")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        for (index, document) in self.documents.iter().enumerate() {
                            let selected = index == active;
                            let title = if document.sheet.modified {
                                format!("{} *", document.name())
                            } else {
                                document.name().to_owned()
                            };
                            let (tab, close_clicked) =
                                worksheet_tab(ui, document.id, &title, selected);
                            if selected && follow_active {
                                tab.scroll_to_me(None);
                            }
                            let menu_mode = tab.id.with("document-menu");
                            if tab.secondary_clicked() {
                                let document_menu = ui.input(|input| input.modifiers.ctrl);
                                ui.data_mut(|data| data.insert_temp(menu_mode, document_menu));
                            }
                            if tab.clicked() || tab.secondary_clicked() {
                                select = Some(index);
                            }
                            if close_clicked || tab.middle_clicked() {
                                close = Some(index);
                            }
                            tab.context_menu(|ui| {
                                if ui.data(|data| data.get_temp::<bool>(menu_mode).unwrap_or(false))
                                {
                                    for (other, document) in self.documents.iter().enumerate() {
                                        if ui
                                            .selectable_label(other == active, document.name())
                                            .clicked()
                                        {
                                            select = Some(other);
                                            ui.close();
                                        }
                                    }
                                } else if let Some(action) =
                                    open_files::file_menu(ui, document, self)
                                {
                                    command = Some((index, action));
                                }
                            });
                            if let Some(path) = &document.sheet.path {
                                tab.on_hover_text(path.display().to_string());
                            }
                        }
                    });
                });
        });
        if let Some((index, action)) = command {
            self.activate_document(index);
            self.action(action, &ui.ctx().clone());
        } else if let Some(index) = close {
            self.ask_close(index);
        } else if let Some(index) = select {
            self.activate_document(index);
            self.document().focus_editor(ui.ctx());
        }
    }
}

fn worksheet_tab(
    ui: &mut Ui,
    document_id: u64,
    title: &str,
    selected: bool,
) -> (egui::Response, bool) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let color = ui.visuals().text_color();
    let measured = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font.clone(), color);
    let title_width = measured.size().x.clamp(36.0, 175.0);
    let close_width = if selected { 18.0 } else { 0.0 };
    let width = title_width + 14.0 + close_width + SHOULDER;
    let (_, rect) = ui.allocate_space(vec2(width, HEIGHT + 1.0));
    let id = ui.make_persistent_id(("worksheet-tab", document_id));
    let close_rect = Rect::from_center_size(
        pos2(
            rect.right() - SHOULDER - close_width / 2.0,
            rect.center().y + 1.0,
        ),
        vec2(close_width, 16.0),
    );
    let mut hit_rect = rect;
    if selected {
        hit_rect.max.x = close_rect.left();
    }
    let response = ui.interact(hit_rect, id, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Tab, ui.is_enabled(), selected, title)
    });

    let visuals = ui.visuals();
    let stroke = visuals.widgets.inactive.bg_stroke;
    let focus_stroke = visuals.selection.stroke;
    let top = rect.top() + if selected { 2.0 } else { 4.0 };
    let base = rect.bottom() - if selected { 0.0 } else { 1.0 };
    let edge = [
        pos2(rect.left() + 0.5, base),
        pos2(rect.left() + 0.5, top + 2.0),
        pos2(rect.left() + 2.5, top),
        pos2(rect.right() - SHOULDER, top),
        pos2(rect.right() - 0.5, base),
    ];
    let fill = if selected {
        visuals.extreme_bg_color
    } else {
        ui.style().interact(&response).bg_fill
    };
    ui.painter().add(egui::Shape::convex_polygon(
        edge.to_vec(),
        fill,
        Stroke::NONE,
    ));
    ui.painter().add(egui::Shape::line(edge.to_vec(), stroke));
    let label_area = Rect::from_min_size(
        rect.left_top() + vec2(7.0, 0.0),
        vec2(title_width, rect.height()),
    );
    let mut label = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(label_area)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    label.add(
        egui::Label::new(egui::RichText::new(title).font(font))
            .truncate()
            .selectable(false),
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            label_area.shrink2(vec2(0.0, 3.0)),
            0,
            focus_stroke,
            egui::StrokeKind::Inside,
        );
    }

    let mut close_clicked = false;
    if selected {
        let close = ui
            .interact(close_rect, id.with("close"), Sense::click())
            .on_hover_text("Close worksheet");
        close.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Close worksheet")
        });
        if close.hovered() || close.has_focus() {
            let style = ui.style().interact(&close);
            ui.painter()
                .rect_filled(close_rect.shrink(1.0), 2, style.bg_fill);
        }
        let center = close_rect.center();
        let stroke = Stroke::new(1.2, color);
        ui.painter()
            .line_segment([center + vec2(-3.0, -3.0), center + vec2(3.0, 3.0)], stroke);
        ui.painter()
            .line_segment([center + vec2(-3.0, 3.0), center + vec2(3.0, -3.0)], stroke);
        close_clicked = close.clicked();
    }
    (response, close_clicked)
}
