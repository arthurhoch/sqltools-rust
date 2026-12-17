use eframe::egui::{self, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::ui::{App, Document, bar_frame, open_files, theme};

const HEIGHT: f32 = 22.0;
const SHOULDER: f32 = 14.0;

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
            ui.horizontal(|ui| {
                let width = (ui.available_width() - HEIGHT - ui.spacing().item_spacing.x).max(1.0);
                egui::ScrollArea::horizontal()
                    .auto_shrink([false, true])
                    .max_width(width)
                    .id_salt("worksheet-tabs-scroll")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 1.0;
                            for (index, document) in self.documents.iter().enumerate() {
                                let selected = index == active;
                                let (tab, close_clicked) = worksheet_tab(ui, document, selected);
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
                                    if ui.data(|data| {
                                        data.get_temp::<bool>(menu_mode).unwrap_or(false)
                                    }) {
                                        select = self.worksheet_menu(ui);
                                    } else if let Some(action) =
                                        open_files::file_menu(ui, document, self)
                                    {
                                        command = Some((index, action));
                                    }
                                });
                                if let Some(path) = &document.sheet.path {
                                    tab.on_hover_text(open_files::display_path(path).as_ref());
                                }
                            }
                        });
                    });
                let button = ui
                    .add_sized(vec2(HEIGHT, HEIGHT), egui::Button::new("▼"))
                    .on_hover_text("Active Files");
                egui::Popup::menu(&button).show(|ui| {
                    if let Some(index) = self.worksheet_menu(ui) {
                        select = Some(index);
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

fn worksheet_tab(ui: &mut Ui, document: &Document, selected: bool) -> (egui::Response, bool) {
    let title = document.name();
    let mut font = egui::TextStyle::Button.resolve(ui.style());
    if selected {
        font.family = egui::FontFamily::Name(theme::TAB_BOLD.into());
    }
    let color = ui.visuals().text_color();
    let measured = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font.clone(), color);
    // Elide only the name. The unsaved marker must stay before the close button.
    let marker = document.sheet.modified.then(|| {
        ui.painter()
            .layout_no_wrap(" *".into(), font.clone(), color)
    });
    let marker_width = marker.as_ref().map_or(0.0, |galley| galley.size().x);
    let title_width = (measured.size().x.ceil() + marker_width).clamp(36.0, 175.0);
    let close_width = if selected { 18.0 } else { 0.0 };
    let width = title_width + 14.0 + close_width + SHOULDER;
    let (_, rect) = ui.allocate_space(vec2(width, HEIGHT + 1.0));
    let id = ui.make_persistent_id(("worksheet-tab", document.id));
    let close_rect = Rect::from_center_size(
        pos2(
            rect.right() - 1.0 - close_width / 2.0,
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
        let label = if document.sheet.modified {
            format!("{title} *")
        } else {
            title.to_owned()
        };
        egui::WidgetInfo::selected(egui::Role::Tab, ui.is_enabled(), selected, label)
    });

    let visuals = ui.visuals();
    let stroke = visuals.widgets.inactive.bg_stroke;
    let focus_stroke = visuals.selection.stroke;
    let top = rect.top() + if selected { 2.0 } else { 4.0 };
    let base = rect.bottom() - if selected { 0.0 } else { 1.0 };
    let edge = [
        pos2(rect.left() + 0.5, base),
        pos2(rect.left() + SHOULDER, top),
        pos2(rect.right() - 2.5, top),
        pos2(rect.right() - 0.5, top + 2.0),
        pos2(rect.right() - 0.5, base),
    ];
    let fill = if selected {
        visuals.extreme_bg_color
    } else if !visuals.dark_mode && !response.hovered() && !response.has_focus() {
        visuals.panel_fill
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
        rect.left_top() + vec2(SHOULDER + 7.0, 0.0),
        vec2(title_width - marker_width, rect.height()),
    );
    if let Some(marker) = marker {
        let origin = label_area.right_center() - vec2(0.0, marker.size().y / 2.0);
        ui.painter().galley(origin, marker, color);
    }
    let mut label = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(label_area)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let text = egui::RichText::new(title).font(font);
    label.add(
        egui::Label::new(if selected { text.strong() } else { text })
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
        theme::paint_close_button(ui, &close);
        close_clicked = close.clicked();
    }
    (response, close_clicked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_modified_tab_keeps_its_marker_between_the_title_and_close_button() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let title = "long-name-with-accents-and-more-characters-than-fit-in-the-tab-ação.sql";
        app.new_document(String::new(), Some(title.into()));
        app.document_mut().sheet.modified = true;
        let mut tab = Rect::NOTHING;
        let mut frame = context.run_ui(egui::RawInput::default(), |ui| {
            let (response, _) = worksheet_tab(ui, app.document(), true);
            tab = response.rect;
        });
        frame.textures_delta.clear();
        let text = |value: &str| {
            frame
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(run) if run.galley.text() == value => Some(run),
                    _ => None,
                })
                .unwrap()
        };
        let name = text(title);
        let marker = text(" *").visual_bounding_rect();
        assert!(name.galley.elided);
        assert!(name.visual_bounding_rect().right() <= marker.left());
        // The tab hit area stops at the left edge of the close button.
        assert!(tab.contains_rect(marker));
    }

    #[test]
    fn active_files_stays_visible_and_selects_a_tab_outside_the_viewport() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        for index in 0..80 {
            app.new_document(String::new(), Some(format!("file-{index:02}.sql")));
        }
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 340.0));
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut output = context.run_ui(input, |ui| app.worksheet_tabs(ui));
            output.textures_delta.clear();
            output.shapes
        };
        let locate = |shapes: &[egui::epaint::ClippedShape], label: &str| {
            shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        let pos = text.pos + text.galley.size() / 2.0;
                        (screen.contains(pos) && shape.clip_rect.contains(pos)).then_some(pos)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing visible {label}"))
        };
        frame(Vec::new());
        let button = locate(&frame(Vec::new()), "▼");
        assert!(button.x > screen.right() - 36.0);
        let mut click = |pos| {
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            frame(Vec::new());
            frame(Vec::new())
        };
        let menu = click(button);
        let first = locate(&menu, "file-00.sql");
        assert!(first.y > button.y + HEIGHT);
        click(first);
        assert_eq!(app.document().name(), "file-00.sql");
    }
}
