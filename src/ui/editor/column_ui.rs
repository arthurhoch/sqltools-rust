use eframe::egui::{self, Context, Id, Rect, Ui, vec2};

use super::{
    Editor, EditorCommand,
    columns::{NumberOptions, Position, Selection},
    consume_exact_key, text_ops,
};

pub(super) enum ColumnDialog {
    Fill { value: String, focus: bool },
    Number(NumberOptions),
}

impl Editor {
    pub(super) fn handle_editor_input(
        &mut self,
        context: &Context,
        text: &mut String,
        settings: &crate::workspace::Settings,
    ) -> bool {
        if self.columns.is_some()
            && context
                .input_mut(|input| consume_exact_key(input, egui::Modifiers::SHIFT, egui::Key::Tab))
        {
            return self.transform_selection(text, EditorCommand::Unindent);
        }
        let Some(columns) = &mut self.columns else {
            return self
                .handle_pair_input(context, text, settings)
                .unwrap_or_else(|| self.handle_tab(context, text));
        };
        let events = context.input_mut(|input| {
            input
                .events
                .extract_if(.., |event| match event {
                    egui::Event::Copy
                    | egui::Event::Cut
                    | egui::Event::Paste(_)
                    | egui::Event::Text(_) => true,
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.command && !modifiers.alt && !modifiers.ctrl => matches!(
                        key,
                        egui::Key::ArrowUp
                            | egui::Key::ArrowDown
                            | egui::Key::ArrowLeft
                            | egui::Key::ArrowRight
                            | egui::Key::Home
                            | egui::Key::End
                            | egui::Key::Delete
                            | egui::Key::Backspace
                            | egui::Key::Tab
                    ),
                    _ => false,
                })
                .collect::<Vec<_>>()
        });
        if events.is_empty() {
            return false;
        }
        let mut changed = false;
        for event in events {
            match event {
                egui::Event::Copy | egui::Event::Cut => {
                    if let Some(value) = columns.copy(text) {
                        context.copy_text(value);
                        if matches!(event, egui::Event::Cut) {
                            changed |= columns.delete(text, false);
                        }
                    }
                }
                egui::Event::Paste(value) | egui::Event::Text(value) => {
                    changed |= columns.paste(text, &value);
                }
                egui::Event::Key { key, modifiers, .. } => match key {
                    egui::Key::Delete | egui::Key::Backspace => {
                        changed |= columns.delete(text, key == egui::Key::Backspace);
                    }
                    egui::Key::Tab if !modifiers.shift => {
                        let at = columns.columns().start;
                        let spaces = " ".repeat(text_ops::next_tab_stop(at) - at);
                        changed |= columns.replace(text, &[&spaces], false);
                    }
                    _ => columns.move_caret(text, key, modifiers.shift),
                },
                _ => {}
            }
        }
        self.sync_column_cursor(text);
        changed
    }

    pub(super) fn track_column_pointer(
        &mut self,
        ui: &Ui,
        output: &egui::text_edit::TextEditOutput,
        line_count: usize,
        cell_width: f32,
        row_height: f32,
    ) {
        let response = &output.response;
        let (started, alt) =
            ui.input(|input| (input.pointer.primary_pressed(), input.modifiers.alt));
        if !response.is_pointer_button_down_on() && !response.clicked() && !response.dragged() {
            return;
        }
        let Some(pointer) = response.interact_pointer_pos() else {
            return;
        };
        let offset = pointer - output.galley_pos;
        let visual = (offset.y / row_height).max(0.0) as usize;
        let line = self
            .folds
            .view()
            .map_or(visual.min(line_count - 1), |view| view.actual(visual));
        let position = Position {
            line,
            column: (offset.x / cell_width).round().max(0.0) as usize,
        };
        if started && (alt || self.columns.is_some()) {
            self.folds.expand_all();
            ui.ctx().request_repaint();
            self.columns = Some(Selection {
                anchor: position,
                caret: position,
            });
        } else if let Some(selection) = &mut self.columns {
            selection.caret = position;
        }
    }

    pub(super) fn paint_column_selection(
        &self,
        ui: &Ui,
        output: &egui::text_edit::TextEditOutput,
        selection: Selection,
        cell_width: f32,
        row_height: f32,
    ) {
        let rows = selection.rows();
        let columns = selection.columns();
        if rows.start() == rows.end() && columns.is_empty() {
            return;
        }
        let origin = output.galley_pos;
        let rect = Rect::from_min_max(
            origin
                + vec2(
                    columns.start as f32 * cell_width,
                    *rows.start() as f32 * row_height,
                ),
            origin
                + vec2(
                    (columns.end as f32 * cell_width).max(columns.start as f32 * cell_width + 1.0),
                    (*rows.end() + 1) as f32 * row_height,
                ),
        );
        let painter = ui
            .painter()
            .with_clip_rect(output.text_clip_rect.intersect(rect));
        if ui.visuals().dark_mode {
            painter.rect_filled(
                rect,
                0.0,
                ui.visuals().selection.bg_fill.gamma_multiply(0.55),
            );
        } else {
            painter.rect_filled(rect, 0.0, egui::Color32::BLACK);
            painter.galley_with_override_text_color(
                origin,
                output.galley.clone(),
                egui::Color32::WHITE,
            );
        }
    }

    pub(super) fn show_column_dialog(&mut self, context: &Context, text: &mut String) -> bool {
        let Some(mut dialog) = self.column_dialog.take() else {
            return false;
        };
        let title = match dialog {
            ColumnDialog::Fill { .. } => "Insert/Fill Columns",
            ColumnDialog::Number(_) => "Insert Number",
        };
        let mut apply = false;
        let mut close = false;
        let response = egui::Modal::new(Id::unique("editor-column-dialog")).show(context, |ui| {
            ui.heading(title);
            match &mut dialog {
                ColumnDialog::Fill { value, focus } => {
                    ui.label("Value to insert into each selected line");
                    let field = ui.text_edit_singleline(value);
                    if std::mem::take(focus) {
                        field.request_focus();
                    }
                }
                ColumnDialog::Number(options) => {
                    egui::Grid::new("column-number-options").show(ui, |ui| {
                        ui.label("First number");
                        ui.add(egui::DragValue::new(&mut options.first));
                        ui.end_row();
                        ui.label("Increment");
                        ui.add(egui::DragValue::new(&mut options.increment));
                        ui.end_row();
                    });
                    ui.checkbox(&mut options.hex, "Hexadecimal");
                    ui.checkbox(&mut options.zeros, "Leading zeros");
                    ui.checkbox(&mut options.skip_blank, "Skip blank lines");
                }
            }
            if self.column_dialog_error {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "The sequence exceeds the supported range.",
                );
            }
            ui.horizontal(|ui| {
                apply = ui.button("OK").clicked();
                close = ui.button("Cancel").clicked();
            });
        });
        if close || response.should_close() {
            self.column_dialog_error = false;
            return false;
        }
        if apply && let Some(selection) = &mut self.columns {
            let result = match &dialog {
                ColumnDialog::Fill { value, .. } => {
                    let keep_selection = !selection.columns().is_empty();
                    Ok(selection.replace(text, &[value], keep_selection))
                }
                ColumnDialog::Number(options) => selection.number(text, options),
            };
            if let Ok(changed) = result {
                self.column_dialog_error = false;
                self.sync_column_cursor(text);
                return changed;
            }
            self.column_dialog_error = true;
        }
        self.column_dialog = Some(dialog);
        false
    }
}
