mod alignment;

use std::{
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

use eframe::egui::{self, Align2, Color32, Context, FontId, Ui};

use self::alignment::{Comparison, Input, Lines};
use super::{App, Document};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Saved,
    Worksheet(u64),
    File,
}

pub(super) struct DiffDialog {
    source: u64,
    target: Target,
    file: Option<PathBuf>,
    compare_on_open: bool,
    pending: Option<Receiver<io::Result<Comparison>>>,
    comparison: Option<Comparison>,
    compared_to: String,
    error: Option<String>,
    hunk: usize,
    jump: bool,
    vertical_offset: f32,
    reset_horizontal: bool,
}

enum Command {
    Compare,
    ChooseFile,
    Close,
}

impl App {
    pub(super) fn open_diff(&mut self) {
        if self.worksheet_diff.is_none() {
            self.worksheet_diff = Some(DiffDialog::new(self.document(), &self.documents));
        }
    }

    pub(super) fn show_diff_dialog(&mut self, context: &Context) {
        let Some(mut dialog) = self.worksheet_diff.take() else {
            return;
        };
        let Some(source) = self.documents.iter().find(|doc| doc.id == dialog.source) else {
            return;
        };
        if std::mem::take(&mut dialog.compare_on_open) && dialog.target != Target::File {
            dialog.compare(context, source, &self.documents);
        }
        dialog.collect();
        match dialog.show(
            context,
            source,
            &self.documents,
            self.preferences.settings.editor_size.clamp(10.0, 30.0),
        ) {
            Some(Command::Close) => return,
            Some(Command::Compare) => dialog.compare(context, source, &self.documents),
            Some(Command::ChooseFile) => {
                let mut chooser = rfd::FileDialog::new();
                if let Some(directory) = source.sheet.path.as_ref().and_then(|path| path.parent()) {
                    chooser = chooser.set_directory(directory);
                }
                if let Some(path) = chooser.pick_file() {
                    dialog.file = Some(path);
                    dialog.compare(context, source, &self.documents);
                }
            }
            None => {}
        }
        self.worksheet_diff = Some(dialog);
    }
}

impl DiffDialog {
    fn new(source: &Document, documents: &[Document]) -> Self {
        let target = if source.sheet.path.is_some() {
            Target::Saved
        } else {
            documents
                .iter()
                .find(|doc| doc.id != source.id)
                .map_or(Target::File, |doc| Target::Worksheet(doc.id))
        };
        Self {
            source: source.id,
            target,
            file: None,
            compare_on_open: true,
            pending: None,
            comparison: None,
            compared_to: String::new(),
            error: None,
            hunk: 0,
            jump: false,
            vertical_offset: 0.0,
            reset_horizontal: true,
        }
    }

    fn compare(&mut self, context: &Context, source: &Document, documents: &[Document]) {
        if self.pending.is_some() {
            return;
        }
        let input = match self.target {
            Target::Saved => source.sheet.path.clone().map(Input::File),
            Target::Worksheet(id) => documents
                .iter()
                .find(|doc| doc.id == id)
                .map(|doc| Input::Worksheet(doc.sheet.text.clone())),
            Target::File => self.file.clone().map(Input::File),
        };
        let Some(input) = input else {
            self.error = Some("Choose a worksheet or file to compare.".into());
            return;
        };
        let left = source.sheet.text.clone();
        let context = context.clone();
        let (sender, receiver) = mpsc::channel();
        self.comparison = None;
        self.error = None;
        self.compared_to = self.target_label(documents);
        match thread::Builder::new()
            .name("sqltools-diff".into())
            .spawn(move || {
                let _ = sender.send(Comparison::read(left, input));
                context.request_repaint();
            }) {
            Ok(_) => self.pending = Some(receiver),
            Err(error) => self.error = Some(format!("Unable to start comparison. {error}")),
        }
    }

    fn collect(&mut self) {
        let Some(pending) = &self.pending else {
            return;
        };
        match pending.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.error = Some("The comparison ended before returning a result.".into());
            }
            Ok(Err(error)) => self.error = Some(format!("Unable to read comparison file. {error}")),
            Ok(Ok(comparison)) => {
                self.hunk = 0;
                self.jump = !comparison.hunks.is_empty();
                self.vertical_offset = 0.0;
                self.reset_horizontal = true;
                self.comparison = Some(comparison);
            }
        }
        self.pending = None;
    }

    fn target_label(&self, documents: &[Document]) -> String {
        match self.target {
            Target::Saved => "Saved file version".into(),
            Target::Worksheet(id) => documents
                .iter()
                .find(|doc| doc.id == id)
                .map_or_else(|| "Other worksheet".into(), |doc| doc.name().to_owned()),
            Target::File => self.file.as_ref().map_or_else(
                || "File".into(),
                |path| {
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                },
            ),
        }
    }

    fn show(
        &mut self,
        context: &Context,
        source: &Document,
        documents: &[Document],
        font_size: f32,
    ) -> Option<Command> {
        let mut command = None;
        let size = context.content_rect().size();
        let modal = egui::Modal::new(egui::Id::unique("worksheet-diff")).show(context, |ui| {
            ui.set_width((size.x - 64.0).clamp(340.0, 1100.0));
            ui.heading("Compare Worksheet");
            ui.add_enabled_ui(self.pending.is_none(), |ui| {
                ui.horizontal(|ui| {
                    ui.label("Compare with");
                    let previous = self.target;
                    egui::ComboBox::from_id_salt("diff-target")
                        .selected_text(self.target_label(documents))
                        .width(250.0)
                        .truncate()
                        .show_ui(ui, |ui| {
                            if source.sheet.path.is_some() {
                                ui.selectable_value(
                                    &mut self.target,
                                    Target::Saved,
                                    "Saved file version",
                                );
                            }
                            for document in documents.iter().filter(|doc| doc.id != self.source) {
                                let target = Target::Worksheet(document.id);
                                let response = ui.add(
                                    egui::Button::selectable(
                                        self.target == target,
                                        document.name(),
                                    )
                                    .truncate(),
                                );
                                if response.clicked() {
                                    self.target = target;
                                }
                                if let Some(path) = &document.sheet.path {
                                    response.on_hover_text(path.display().to_string());
                                }
                            }
                            ui.selectable_value(&mut self.target, Target::File, "File…");
                        });
                    if self.target == Target::File && ui.button("Choose File…").clicked() {
                        command = Some(Command::ChooseFile);
                    }
                    let can_compare = self.target != Target::File || self.file.is_some();
                    if ui
                        .add_enabled(can_compare, egui::Button::new("Compare"))
                        .clicked()
                        || (self.target != previous && can_compare)
                    {
                        command = Some(Command::Compare);
                    } else if self.target != previous {
                        self.comparison = None;
                        self.error = None;
                    }
                });
            });
            ui.separator();
            if self.pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Comparing…");
                });
            } else if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            } else if self.comparison.is_some() {
                self.show_comparison(
                    ui,
                    source.name(),
                    (size.y - 166.0).clamp(140.0, 620.0),
                    font_size,
                );
            } else {
                ui.label("Choose a file to compare.");
            }
            ui.separator();
            if ui.button("Close").clicked() {
                command = Some(Command::Close);
            }
        });
        if modal.should_close() {
            command = Some(Command::Close);
        }
        command
    }

    fn show_comparison(&mut self, ui: &mut Ui, source_name: &str, height: f32, font_size: f32) {
        let Some(comparison) = &self.comparison else {
            return;
        };
        let count = comparison.hunks.len();
        if count == 0 {
            ui.label("No differences.");
        } else {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(count > 1, egui::Button::new("Previous Change"))
                    .clicked()
                {
                    self.hunk = adjacent_hunk(self.hunk, count, false);
                    self.jump = true;
                }
                if ui
                    .add_enabled(count > 1, egui::Button::new("Next Change"))
                    .clicked()
                {
                    self.hunk = adjacent_hunk(self.hunk, count, true);
                    self.jump = true;
                }
                ui.label(format!("Change {} of {count}", self.hunk + 1));
            });
        }

        let font = FontId::monospace(font_size);
        let (row_height, cell_width) = ui.fonts_mut(|fonts| {
            (
                fonts.row_height(&font) + 1.0,
                fonts.glyph_width(&font, '0').max(1.0),
            )
        });
        let current = comparison.hunks.get(self.hunk);
        if std::mem::take(&mut self.jump)
            && let Some(hunk) = current
        {
            let row_stride = row_height + ui.spacing().item_spacing.y;
            self.vertical_offset = hunk.start.saturating_sub(2) as f32 * row_stride;
        }
        let render = View {
            comparison,
            height,
            font,
            row_height,
            cell_width,
            vertical_offset: self.vertical_offset,
            hunk: current,
            reset_horizontal: std::mem::take(&mut self.reset_horizontal),
        };
        let (left, right) = ui.columns_const(|[left, right]| {
            left.add(egui::Label::new(source_name).truncate());
            right.add(egui::Label::new(&self.compared_to).truncate());
            (
                render.pane(left, Side::Left),
                render.pane(right, Side::Right),
            )
        });
        let synchronized =
            if (right - self.vertical_offset).abs() > (left - self.vertical_offset).abs() {
                right
            } else {
                left
            };
        if synchronized != self.vertical_offset {
            self.vertical_offset = synchronized;
            ui.ctx().request_repaint();
        }
    }
}

fn adjacent_hunk(index: usize, count: usize, forward: bool) -> usize {
    if forward {
        (index + 1) % count
    } else {
        index.checked_sub(1).unwrap_or(count - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Side {
    Left,
    Right,
}

struct View<'a> {
    comparison: &'a Comparison,
    height: f32,
    font: FontId,
    row_height: f32,
    cell_width: f32,
    vertical_offset: f32,
    hunk: Option<&'a std::ops::Range<usize>>,
    reset_horizontal: bool,
}

impl View<'_> {
    fn pane(&self, ui: &mut Ui, side: Side) -> f32 {
        let (lines, other) = match side {
            Side::Left => (&self.comparison.left, &self.comparison.right),
            Side::Right => (&self.comparison.right, &self.comparison.left),
        };
        let gutter = (lines.len().max(1).ilog10() as f32 + 4.0) * self.cell_width;
        let show_no_final_newline = !lines.has_final_newline() && other.has_final_newline();
        let marker_width = if show_no_final_newline {
            20.0 * self.cell_width
        } else {
            0.0
        };
        let width = (gutter + lines.widest as f32 * self.cell_width * 1.05 + marker_width)
            .max(ui.available_width() - ui.spacing().scroll.allocated_width());
        let mut scroll = egui::ScrollArea::both()
            .id_salt(side)
            .max_height(self.height)
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .vertical_scroll_offset(self.vertical_offset);
        if self.reset_horizontal {
            scroll = scroll.horizontal_scroll_offset(0.0);
        }
        let result = scroll.show_rows(
            ui,
            self.row_height,
            self.comparison.row_count,
            |ui, rows| {
                for row in rows {
                    let aligned = self.comparison.row(row);
                    let line = match side {
                        Side::Left => aligned.left,
                        Side::Right => aligned.right,
                    };
                    let selected = self.hunk.is_some_and(|hunk| hunk.contains(&row));
                    self.paint_row(
                        ui,
                        RowView {
                            lines,
                            line,
                            marker: match (aligned.changed, line, side) {
                                (false, _, _) | (_, None, _) => "",
                                (true, Some(_), Side::Left) => "−",
                                (true, Some(_), Side::Right) => "+",
                            },
                            side,
                            changed: aligned.changed,
                            selected,
                            show_no_final_newline,
                            width,
                            gutter,
                        },
                    );
                }
            },
        );
        result.state.clamped_offset().y
    }

    fn paint_row(&self, ui: &mut Ui, row: RowView<'_>) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(row.width, self.row_height), egui::Sense::click());
        let visuals = ui.visuals();
        let fill = match (row.changed, row.line.is_some(), visuals.dark_mode, row.side) {
            (true, true, false, Side::Left) => Color32::from_rgb(255, 219, 218),
            (true, true, false, Side::Right) => Color32::from_rgb(219, 240, 213),
            (true, true, true, Side::Left) => Color32::from_rgb(90, 43, 45),
            (true, true, true, Side::Right) => Color32::from_rgb(41, 75, 46),
            (true, false, _, _) => visuals.faint_bg_color,
            (false, _, _, _) => visuals.extreme_bg_color,
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, fill);
        if row.selected {
            painter.rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
                0.0,
                visuals.selection.stroke.color,
            );
        }
        let Some(index) = row.line else {
            return;
        };
        let (text, terminated) = row.lines.get(index);
        let center_y = rect.center().y;
        let text_color = visuals.text_color();
        painter.text(
            egui::pos2(rect.left() + self.cell_width, center_y),
            Align2::LEFT_CENTER,
            row.marker,
            self.font.clone(),
            text_color,
        );
        painter.text(
            egui::pos2(rect.left() + row.gutter - self.cell_width, center_y),
            Align2::RIGHT_CENTER,
            index + 1,
            self.font.clone(),
            visuals.weak_text_color(),
        );
        let text_rect = painter.text(
            egui::pos2(rect.left() + row.gutter, center_y),
            Align2::LEFT_CENTER,
            text,
            self.font.clone(),
            text_color,
        );
        if !terminated && row.show_no_final_newline {
            painter.text(
                egui::pos2(text_rect.right() + self.cell_width, center_y),
                Align2::LEFT_CENTER,
                "No final newline",
                self.font.clone(),
                visuals.weak_text_color(),
            );
        }
        response.context_menu(|ui| {
            if ui.button("Copy Line").clicked() {
                ui.ctx().copy_text(text.to_owned());
                ui.close();
            }
        });
    }
}

struct RowView<'a> {
    lines: &'a Lines,
    line: Option<usize>,
    marker: &'static str,
    side: Side,
    changed: bool,
    selected: bool,
    show_no_final_newline: bool,
    width: f32,
    gutter: f32,
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn change_navigation_wraps_in_both_directions() {
        assert_eq!(adjacent_hunk(0, 3, false), 2);
        assert_eq!(adjacent_hunk(2, 3, true), 0);
        assert_eq!(adjacent_hunk(1, 3, true), 2);
        assert_eq!(adjacent_hunk(2, 3, false), 1);
        assert_eq!(adjacent_hunk(0, 1, false), 0);
    }

    #[test]
    fn long_target_title_keeps_diff_controls_visible_at_the_minimum_window_size() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let target_title = "W".repeat(190);
        app.document_mut().sheet.label = Some(target_title.clone());
        app.new_document(
            "select 2 from dual;".into(),
            Some("Current worksheet".into()),
        );
        let mut dialog = DiffDialog::new(app.document(), &app.documents);
        dialog.compared_to = target_title;
        dialog.comparison = Some(
            Comparison::read(
                app.document().sheet.text.clone(),
                Input::Worksheet("select 1 from dual;".into()),
            )
            .unwrap(),
        );

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(740.0, 470.0));
        let paint = |dialog: &mut DiffDialog| {
            let mut frame = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    dialog.show(ui.ctx(), app.document(), &app.documents, 14.0);
                },
            );
            frame.textures_delta.clear();
            frame.shapes
        };
        let _ = paint(&mut dialog);
        let _ = paint(&mut dialog);
        let shapes = paint(&mut dialog);
        for label in [
            "Compare Worksheet",
            "Compare",
            "Previous Change",
            "Next Change",
            "Close",
        ] {
            let (bounds, clip) = shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => Some((
                        text.visual_bounding_rect(),
                        shape.clip_rect.intersect(screen),
                    )),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Diff control {label} was not rendered"));
            assert!(
                clip.expand(1.0).contains_rect(bounds),
                "Diff control {label} was clipped"
            );
        }
    }

    #[test]
    fn saved_file_and_worksheet_targets_compare_captured_content_without_writing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("saved.sql");
        let saved = "select 'saved';\r\n";
        std::fs::write(&path, saved).unwrap();
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.document_mut().sheet.path = Some(path.clone());
        app.document_mut().sheet.text = "select 'current';\n".into();
        app.open_diff();
        let mut dialog = app.worksheet_diff.take().unwrap();
        let source_id = dialog.source;
        assert!(dialog.target == Target::Saved);
        app.new_document("select 'other';\n".into(), Some("Other".into()));
        let source = app
            .documents
            .iter()
            .find(|doc| doc.id == source_id)
            .unwrap();
        let receive = |dialog: &mut DiffDialog| {
            dialog
                .pending
                .take()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap()
        };
        dialog.compare(&context, source, &app.documents);
        let comparison = receive(&mut dialog);
        assert_eq!(comparison.left.get(0).0, "select 'current';");
        assert_eq!(comparison.right.get(0).0, "select 'saved';");

        dialog.target = Target::Worksheet(app.document().id);
        dialog.compare(&context, source, &app.documents);
        let comparison = receive(&mut dialog);
        assert_eq!(comparison.right.get(0).0, "select 'other';");
        assert_eq!(std::fs::read_to_string(path).unwrap(), saved);
    }

    #[test]
    fn next_change_scrolls_both_panes_and_renders_only_visible_lines() {
        let context = Context::default();
        let app = App::initialize(&context, None, Vec::new());
        let mut dialog = DiffDialog::new(app.document(), &app.documents);
        let between = "select 1;\n".repeat(100_000);
        dialog.comparison = Some(
            Comparison::read(
                format!("old first\n{between}old last\n"),
                Input::Worksheet(format!("new first\n{between}new last")),
            )
            .unwrap(),
        );
        dialog.jump = true;
        let render = |dialog: &mut DiffDialog, events| {
            let mut frame = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 620.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| dialog.show_comparison(ui, "Current worksheet", 240.0, 14.0),
            );
            frame.textures_delta.clear();
            frame
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => {
                        let position = text.pos + text.galley.rect.center().to_vec2();
                        Some((text.galley.text().to_owned(), position))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let initial = render(&mut dialog, Vec::new());
        assert!(initial.iter().any(|(text, _)| text == "old first"));
        assert!(initial.iter().any(|(text, _)| text == "new first"));
        assert!(!initial.iter().any(|(text, _)| text == "old last"));
        let (_, next) = initial
            .iter()
            .find(|(text, _)| text == "Next Change")
            .unwrap();
        let click = |pressed| egui::Event::PointerButton {
            pos: *next,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        render(
            &mut dialog,
            vec![egui::Event::PointerMoved(*next), click(true)],
        );
        render(&mut dialog, vec![click(false)]);
        let tail = render(&mut dialog, Vec::new());
        assert!(tail.iter().any(|(text, _)| text == "Change 2 of 2"));
        assert!(tail.iter().any(|(text, _)| text == "old last"));
        assert!(tail.iter().any(|(text, _)| text == "new last"));
        assert!(tail.iter().any(|(text, _)| text == "No final newline"));
        assert!(!tail.iter().any(|(text, _)| text == "old first"));
        assert!(tail.len() < 250, "{}", tail.len());
    }
}
