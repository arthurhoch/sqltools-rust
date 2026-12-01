use std::{ops::Range, sync::Arc};

use eframe::egui::{
    self, Align2, Color32, Context, FontId, Id, Rect, Response, RichText, Sense, Stroke, Ui,
    ViewportCommand, pos2,
    text::{CCursor, CCursorRange, LayoutJob, TextFormat},
    vec2,
};

use crate::script::{self, TokenKind};

use super::{Action, App, accent, bar_frame};

pub(super) struct Editor {
    pub selection: Range<usize>,
    pub caret: usize,
    pub line_column: (usize, usize),
    pub goto: Option<usize>,
    cursor: Option<Range<usize>>,
    highlights: Option<(String, f32, bool, Arc<egui::Galley>)>,
    completion: Vec<String>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            selection: 0..0,
            caret: 0,
            line_column: (1, 1),
            goto: None,
            cursor: None,
            highlights: None,
            completion: Vec::new(),
        }
    }
}

pub(super) fn editor_id(id: u64) -> Id {
    Id::unique(("worksheet-text", id))
}

impl Editor {
    fn show(
        &mut self,
        ui: &mut Ui,
        id: u64,
        sheet: &mut crate::workspace::Worksheet,
        settings: &crate::workspace::Settings,
    ) -> bool {
        let font_size = settings.editor_size.clamp(10.0, 30.0);
        let justify = ui.available_width();
        let height = ui.available_height();
        let row_height = ui.fonts_mut(|fonts| fonts.row_height(&FontId::monospace(font_size)));
        let goto = self.goto.take().inspect(|&line| {
            let character = line_offset(&sheet.text, line);
            if self.cursor.is_none() {
                self.cursor = Some(character..character);
            }
        });
        let mut scroll = egui::ScrollArea::both()
            .id_salt(("editor-scroll", id))
            .auto_shrink([false, false]);
        if let Some(line) = goto {
            scroll = scroll
                .vertical_scroll_offset(((line.saturating_sub(2) as f32) * row_height).max(0.0));
        }
        let mut changed = false;
        scroll.show_viewport(ui, |ui, viewport| {
            let gutter = if settings.line_numbers { 45.0 } else { 16.0 };
            let start = ui.cursor().min;
            let h = height.max(
                row_height * (sheet.text.bytes().filter(|&byte| byte == b'\n').count() + 1) as f32
                    + 8.0,
            );
            let gutter_rect = Rect::from_min_size(start, vec2(gutter - 1.0, h));
            ui.painter()
                .rect_filled(gutter_rect, 0.0, ui.visuals().faint_bg_color);
            if !ui.visuals().dark_mode {
                let y = start.y + 3.0 + self.line_column.0.saturating_sub(1) as f32 * row_height;
                let line = Rect::from_min_max(
                    pos2(start.x + gutter, y),
                    pos2(start.x + justify, y + row_height),
                );
                ui.painter()
                    .rect_filled(line, 0.0, Color32::from_rgb(255, 255, 192));
            }
            ui.painter().vline(
                gutter_rect.right(),
                gutter_rect.y_range(),
                Stroke::new(1.0, ui.visuals().window_stroke.color),
            );
            if settings.column_marker {
                let char_width =
                    ui.fonts_mut(|fonts| fonts.glyph_width(&FontId::monospace(font_size), '0'));
                let x = start.x + gutter + 7.0 + 80.0 * char_width;
                ui.painter().vline(
                    x,
                    gutter_rect.y_range(),
                    Stroke::new(1.0, ui.visuals().window_stroke.color.gamma_multiply(0.55)),
                );
            }
            let color = ui.visuals().weak_text_color();
            let first_line = (viewport.top() / row_height).floor().max(0.0) as usize;
            let last_line = (viewport.bottom() / row_height).ceil() as usize + 1;
            let line_count = sheet.text.bytes().filter(|&byte| byte == b'\n').count() + 1;
            for line in first_line..last_line.min(line_count) {
                let y = start.y + 4.0 + line as f32 * row_height;
                let is_bookmarked = sheet.bookmarks.contains(&(line + 1));
                if is_bookmarked {
                    ui.painter()
                        .circle_filled(pos2(start.x + 8.0, y + 6.0), 3.0, accent(ui));
                }
                let color = if self.line_column.0 == line + 1 {
                    accent(ui)
                } else {
                    color
                };
                if settings.line_numbers {
                    ui.painter().text(
                        pos2(start.x + gutter - 8.0, y),
                        Align2::RIGHT_TOP,
                        line + 1,
                        FontId::monospace(font_size - 1.0),
                        color,
                    );
                }
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (rect, response) = ui.allocate_exact_size(vec2(gutter, h), Sense::click());
                if response.clicked()
                    && let Some(position) = response.interact_pointer_pos()
                {
                    let line = ((position.y - rect.top() - 4.0) / row_height)
                        .floor()
                        .max(0.0) as usize
                        + 1;
                    if line <= line_count {
                        toggle_bookmark(&mut sheet.bookmarks, line);
                        changed = true;
                    }
                }
                ui.add_space(7.0);
                let text_id = editor_id(id);
                if let Some(range) = self.cursor.take() {
                    let mut state =
                        egui::TextEdit::load_state(ui.ctx(), text_id).unwrap_or_default();
                    state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(range.start),
                        CCursor::new(range.end),
                    )));
                    state.store(ui.ctx(), text_id);
                    ui.memory_mut(|memory| memory.request_focus(text_id));
                }
                let dark = ui.visuals().dark_mode;
                let highlights = &mut self.highlights;
                let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
                    let text = text.as_str();
                    if let Some((cached, size, cached_dark, galley)) = highlights
                        && *size == font_size
                        && *cached_dark == dark
                        && cached == text
                    {
                        return Arc::clone(galley);
                    }
                    let job = highlight(text, font_size, dark);
                    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    *highlights = Some((text.to_owned(), font_size, dark, Arc::clone(&galley)));
                    galley
                };
                let output = egui::TextEdit::multiline(&mut sheet.text)
                    .id(text_id)
                    .code_editor()
                    .frame(egui::Frame::NONE)
                    .font(FontId::monospace(font_size))
                    .hint_text("Enter SQL or PL/SQL…")
                    .margin(egui::Margin::symmetric(8, 4))
                    .desired_rows(((height - 10.0) / row_height).max(1.0) as usize)
                    .desired_width((justify - gutter - 22.0).max(150.0))
                    .layouter(&mut layouter)
                    .show(ui);
                if output.response.changed() {
                    sheet.modified = true;
                    self.completion.clear();
                    changed = true;
                }
                if let Some(range) = output.cursor_range {
                    let [start, end] = range.sorted_cursors();
                    self.selection = start.index.into()..end.index.into();
                    self.caret = range.primary.index.into();
                    let caret = script::char_to_byte(&sheet.text, self.caret);
                    let prefix = &sheet.text[..caret];
                    self.line_column = (
                        prefix.bytes().filter(|&byte| byte == b'\n').count() + 1,
                        prefix
                            .rsplit('\n')
                            .next()
                            .map_or(1, |last| last.chars().count() + 1),
                    );
                }
                editor_context(output.response.response, ui);
            });
        });
        changed
    }

    pub(super) fn select_bytes(&mut self, text: &str, range: Range<usize>) {
        let start = text[..range.start].chars().count();
        let end = start + text[range].chars().count();
        self.cursor = Some(start..end);
        self.selection = start..end;
        self.caret = end;
    }
}

fn editor_context(response: Response, ui: &Ui) {
    response.context_menu(|menu| {
        for (title, command) in [
            ("Cut", ViewportCommand::RequestCut),
            ("Copy", ViewportCommand::RequestCopy),
            ("Paste", ViewportCommand::RequestPaste),
        ] {
            if menu.button(title).clicked() {
                response.request_focus();
                ui.ctx().send_viewport_cmd(command);
                menu.close();
            }
        }
    });
}

fn line_offset(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    text.chars()
        .enumerate()
        .filter(|&(_, c)| c == '\n')
        .nth(line - 2)
        .map_or(text.chars().count(), |(index, _)| index + 1)
}

fn highlight(text: &str, size: f32, dark: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for token in script::tokens(text) {
        let word = &text[token.bytes];
        let colors = match token.kind {
            TokenKind::Comment => ((128, 128, 128), (139, 173, 150)),
            TokenKind::Literal => ((0, 128, 0), (233, 152, 137)),
            TokenKind::Identifier => ((0, 0, 0), (226, 198, 127)),
            TokenKind::Bind => ((212, 0, 0), (218, 165, 239)),
            TokenKind::Word if script::is_keyword(word) => ((0, 0, 128), (136, 180, 252)),
            TokenKind::Word if word.as_bytes().first().is_some_and(u8::is_ascii_digit) => {
                ((0, 128, 0), (139, 173, 150))
            }
            _ => ((0, 0, 0), (217, 222, 232)),
        };
        let (r, g, b) = if dark { colors.1 } else { colors.0 };
        let color = Color32::from_rgb(r, g, b);
        let mut format = TextFormat::simple(FontId::monospace(size), color);
        if matches!(token.kind, TokenKind::Word)
            && script::is_keyword(word)
            && !matches!(
                word.to_ascii_uppercase().as_str(),
                "BEGIN"
                    | "DECLARE"
                    | "END"
                    | "EXCEPTION"
                    | "IF"
                    | "THEN"
                    | "ELSE"
                    | "ELSIF"
                    | "LOOP"
            )
        {
            format.underline = Stroke::new(1.0, color);
        }
        job.append(word, 0.0, format);
    }
    job
}

impl App {
    pub(super) fn editor_panel(&mut self, ui: &mut Ui) {
        let mut close = None;
        bar_frame(ui, 4, 3).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt("worksheet-tabs-scroll")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut active = self.active;
                        for (index, document) in self.documents.iter().enumerate() {
                            let title = if document.sheet.modified {
                                format!("{} *", document.name())
                            } else {
                                document.name().to_string()
                            };
                            ui.push_id(document.id, |ui| {
                                let response = if ui.visuals().dark_mode {
                                    ui.selectable_label(active == index, title)
                                } else {
                                    let fill = if active == index {
                                        Color32::from_rgb(202, 218, 182)
                                    } else {
                                        Color32::from_rgb(220, 226, 237)
                                    };
                                    ui.add(
                                        egui::Button::new(title)
                                            .fill(fill)
                                            .stroke(Stroke::new(1.0, Color32::from_gray(159))),
                                    )
                                };
                                if response.clicked() {
                                    active = index;
                                }
                                if response.middle_clicked()
                                    || ui
                                        .small_button("×")
                                        .on_hover_text("Close worksheet")
                                        .clicked()
                                {
                                    close = Some(index);
                                }
                                if let Some(path) = &document.sheet.path {
                                    response.on_hover_text(path.display().to_string());
                                }
                            });
                        }
                        if self.active != active {
                            self.active = active;
                            self.dirty_snapshot = true;
                        }
                        ui.separator();
                        if ui
                            .small_button("+")
                            .on_hover_text("New worksheet")
                            .clicked()
                        {
                            self.new_document(String::new(), None);
                        }
                    });
                });
        });
        if let Some(index) = close {
            self.ask_close(index);
        }

        let mut complete = None;
        let document = self.document();
        if !document.editor.completion.is_empty() {
            bar_frame(ui, 7, 3).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Complete").small().strong());
                    for keyword in &document.editor.completion {
                        if ui.small_button(keyword).clicked() {
                            complete = Some(keyword.clone());
                        }
                    }
                    if ui.small_button("×").clicked() {
                        complete = Some(String::new());
                    }
                });
            });
        }
        if let Some(text) = complete {
            let doc = self.document_mut();
            doc.editor.completion.clear();
            if !text.is_empty() {
                let range = completion_range(&doc.sheet.text, doc.editor.caret);
                replace_range(doc, range, &text);
                self.dirty_snapshot = true;
            }
        }
        let settings = &self.preferences.settings;
        if settings.ruler {
            let left = if settings.line_numbers { 52.0 } else { 23.0 };
            ruler(ui, settings.editor_size.clamp(10.0, 30.0), left);
        }
        let document = &mut self.documents[self.active];
        if document
            .editor
            .show(ui, document.id, &mut document.sheet, settings)
        {
            self.dirty_snapshot = true;
        }
    }

    pub(super) fn edit_menu(&mut self, ui: &mut Ui, context: &Context) {
        self.menu_entries(
            ui,
            context,
            &[
                ("Undo", Action::Undo),
                ("Redo", Action::Redo),
                ("Cut", Action::Cut),
                ("Copy", Action::Copy),
                ("Paste", Action::Paste),
                ("Duplicate Line or Selection", Action::Duplicate),
                ("Find / Replace…", Action::Find),
            ],
        );
    }

    pub(super) fn encoding_menu(&mut self, ui: &mut Ui) {
        use crate::workspace::Encoding;
        ui.menu_button("File Encoding", |ui| {
            for (label, encoding) in [
                ("UTF-8", Encoding::Utf8),
                ("UTF-8 with BOM", Encoding::Utf8Bom),
                ("UTF-16 LE with BOM", Encoding::Utf16Le),
                ("UTF-16 BE with BOM", Encoding::Utf16Be),
                ("Windows-1252", Encoding::Windows1252),
            ] {
                if ui
                    .selectable_value(&mut self.document_mut().sheet.encoding, encoding, label)
                    .changed()
                {
                    self.document_mut().sheet.modified = true;
                    self.dirty_snapshot = true;
                    ui.close();
                }
            }
        });
    }

    pub(super) fn template_menu(&mut self, ui: &mut Ui) {
        ui.menu_button("PL/SQL Templates", |ui| {
            let document = self.document();
            let range = completion_range(&document.sheet.text, document.editor.caret);
            let prefix = document.sheet.text[range].to_ascii_uppercase();
            let templates = crate::legacy::templates();
            for template in templates.iter().filter(|template| {
                prefix.is_empty()
                    || (prefix.len() >= template.min_prefix
                        && template.keyword.starts_with(&prefix))
            }) {
                if ui.button(&template.name).clicked() {
                    self.insert_template(template);
                    ui.close();
                }
            }
            ui.menu_button("All Templates", |ui| {
                for template in templates {
                    if ui.button(&template.name).clicked() {
                        self.insert_template(template);
                        ui.close();
                    }
                }
            });
        });
    }

    fn insert_template(&mut self, template: &crate::legacy::Template) {
        let document = self.document_mut();
        let range = completion_range(&document.sheet.text, document.editor.caret);
        let start = range.start;
        replace_range(document, range, &template.text);
        let line = line_offset(&template.text, template.line + 1);
        let column = template
            .text
            .lines()
            .nth(template.line)
            .map_or(0, |line| line.chars().count().min(template.column));
        let offset = start + script::char_to_byte(&template.text, line + column);
        document
            .editor
            .select_bytes(&document.sheet.text, offset..offset);
        self.dirty_snapshot = true;
    }

    pub(super) fn editor_action(&mut self, action: Action, context: &Context) {
        if matches!(action, Action::Autocomplete) {
            self.complete();
            return;
        }
        if matches!(action, Action::Complete) {
            let document = self.document();
            let range = completion_range(&document.sheet.text, document.editor.caret);
            let prefix = document.sheet.text[range].to_ascii_uppercase();
            let template = crate::legacy::templates()
                .iter()
                .find(|template| template.keyword == prefix);
            if let Some(template) = template {
                self.insert_template(template);
            } else {
                self.complete();
            }
            return;
        }
        let document = self.document_mut();
        let command = match action {
            Action::Cut => Some(ViewportCommand::RequestCut),
            Action::Copy => Some(ViewportCommand::RequestCopy),
            Action::Paste => Some(ViewportCommand::RequestPaste),
            _ => None,
        };
        if let Some(command) = command {
            context.memory_mut(|memory| memory.request_focus(editor_id(document.id)));
            context.send_viewport_cmd(command);
            return;
        }
        if matches!(action, Action::Undo | Action::Redo) {
            context.memory_mut(|memory| memory.request_focus(editor_id(document.id)));
            let modifiers = if matches!(action, Action::Redo) {
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
            } else {
                egui::Modifiers::COMMAND
            };
            context.input_mut(|input| {
                input.events.push(egui::Event::Key {
                    key: egui::Key::Z,
                    physical_key: Some(egui::Key::Z),
                    pressed: true,
                    repeat: false,
                    modifiers,
                });
            });
            return;
        }
        let text = &document.sheet.text;
        let selection = script::char_to_byte(text, document.editor.selection.start)
            ..script::char_to_byte(text, document.editor.selection.end);
        let at = script::char_to_byte(text, document.editor.caret);
        let start = if selection.is_empty() {
            at
        } else {
            selection.start
        };
        let end = if selection.is_empty() {
            at
        } else {
            selection.end
        };
        let line = text[..start].rfind('\n').map_or(0, |index| index + 1)
            ..text[end..]
                .find('\n')
                .map_or(text.len(), |index| end + index);
        match action {
            Action::ToggleBookmark => {
                toggle_bookmark(&mut document.sheet.bookmarks, document.editor.line_column.0)
            }
            Action::NextBookmark => {
                document.editor.goto = document
                    .sheet
                    .bookmarks
                    .iter()
                    .copied()
                    .find(|&line| line > document.editor.line_column.0)
                    .or_else(|| document.sheet.bookmarks.first().copied());
            }
            Action::PreviousBookmark => {
                document.editor.goto = document
                    .sheet
                    .bookmarks
                    .iter()
                    .copied()
                    .rev()
                    .find(|&line| line < document.editor.line_column.0)
                    .or_else(|| document.sheet.bookmarks.last().copied());
            }
            Action::ClearBookmarks => document.sheet.bookmarks.clear(),
            Action::Format => {
                let range = if selection.is_empty() {
                    0..text.len()
                } else {
                    selection
                };
                let formatted = format_sql(&text[range.clone()]);
                if formatted != text[range.clone()] {
                    replace_range(document, range, &formatted);
                }
            }
            Action::Upper | Action::Lower => {
                let range = if selection.is_empty() {
                    completion_range(text, document.editor.caret)
                } else {
                    selection
                };
                let normalized = if matches!(action, Action::Upper) {
                    text[range.clone()].to_uppercase()
                } else {
                    text[range.clone()].to_lowercase()
                };
                if text[range.clone()] != normalized {
                    replace_range(document, range, &normalized);
                }
            }
            Action::Duplicate => {
                let (range, snippet) = if selection.is_empty() {
                    let snippet = format!("\n{}", &text[line.clone()]);
                    (line.end..line.end, snippet)
                } else {
                    (selection.end..selection.end, text[selection].into())
                };
                replace_range(document, range, &snippet);
            }
            Action::Comment => {
                let source = &text[line.clone()];
                let uncomment = source
                    .split('\n')
                    .all(|line| line.trim_start().starts_with("--") || line.trim().is_empty());
                let changed = source
                    .split('\n')
                    .map(|line| {
                        let content = line.trim_start_matches([' ', '\t']);
                        let indentation = &line[..line.len() - content.len()];
                        if let Some(rest) = content.strip_prefix("--").filter(|_| uncomment) {
                            format!("{indentation}{}", rest.strip_prefix(' ').unwrap_or(rest))
                        } else if !uncomment {
                            format!("{indentation}-- {content}")
                        } else {
                            line.into()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                replace_range(document, line, &changed);
            }
            _ => return,
        }
        context.memory_mut(|memory| memory.request_focus(editor_id(document.id)));
        self.dirty_snapshot = true;
    }

    fn complete(&mut self) {
        let document = self.document();
        let range = completion_range(&document.sheet.text, document.editor.caret);
        let prefix = document.sheet.text[range].to_ascii_uppercase();
        let mut choices: Vec<_> = [
            "SELECT",
            "FROM",
            "WHERE",
            "GROUP BY",
            "ORDER BY",
            "HAVING",
            "INNER JOIN",
            "LEFT JOIN",
            "INSERT INTO",
            "UPDATE",
            "DELETE FROM",
            "MERGE INTO",
            "CREATE TABLE",
            "CREATE OR REPLACE",
            "BEGIN",
            "DECLARE",
            "EXCEPTION",
            "COMMIT",
            "ROLLBACK",
            "DBMS_OUTPUT.PUT_LINE",
            "DUAL",
            "FETCH FIRST",
        ]
        .iter()
        .map(|choice| (*choice).into())
        .chain(
            self.browser
                .objects
                .iter()
                .map(|object| object.name.clone()),
        )
        .filter(|choice: &String| {
            choice.to_ascii_uppercase().starts_with(&prefix)
                && !choice.eq_ignore_ascii_case(&prefix)
        })
        .take(20)
        .collect();
        choices.sort_unstable();
        choices.dedup();
        if choices.is_empty() {
            self.notice("No matching completions.");
        } else {
            self.document_mut().editor.completion = choices;
        }
    }
}

fn ruler(ui: &mut Ui, size: f32, gutter: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, ui.visuals().panel_fill);
    let stroke = Stroke::new(1.0, ui.visuals().window_stroke.color);
    painter.hline(rect.x_range(), rect.bottom(), stroke);
    let step = ui
        .fonts_mut(|fonts| fonts.glyph_width(&FontId::monospace(size), '0'))
        .max(5.0);
    let left = rect.left() + gutter;
    let max = ((rect.right() - left) / step).max(0.0) as usize;
    for column in 0..max {
        let x = left + column as f32 * step;
        let height = if column.is_multiple_of(10) { 5.0 } else { 2.0 };
        painter.vline(x, rect.bottom() - height..=rect.bottom(), stroke);
        if column.is_multiple_of(10) && column > 0 {
            painter.text(
                pos2(x, rect.top()),
                Align2::CENTER_TOP,
                column,
                FontId::monospace(8.0),
                ui.visuals().text_color(),
            );
        }
    }
}

fn completion_range(text: &str, caret: usize) -> Range<usize> {
    let at = script::char_to_byte(text, caret);
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| c.is_alphanumeric() || matches!(c, '_' | '#' | '$'))
        .last()
        .map_or(at, |(index, _)| index);
    start..at
}

fn toggle_bookmark(bookmarks: &mut Vec<usize>, line: usize) {
    match bookmarks.binary_search(&line) {
        Ok(index) => {
            bookmarks.remove(index);
        }
        Err(index) => bookmarks.insert(index, line),
    }
}

pub(super) fn replace_range(document: &mut super::Document, range: Range<usize>, value: &str) {
    let start = range.start;
    document.sheet.text.replace_range(range, value);
    document.sheet.modified = true;
    document
        .editor
        .select_bytes(&document.sheet.text, start..start + value.len());
}

fn format_sql(text: &str) -> String {
    let mut output = String::new();
    let mut offset = 0;
    for statement in script::split(text) {
        let sql = statement.text(text);
        let keyword = sql
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if statement.command == script::Command::Sql
            && matches!(
                keyword.as_str(),
                "SELECT" | "UPDATE" | "INSERT" | "DELETE" | "MERGE"
            )
            && !sql.contains("q'")
            && !sql.contains("Q'")
        {
            output.push_str(&text[offset..statement.bytes.start]);
            let config = sqlformat::FormatOptions {
                uppercase: Some(true),
                ..Default::default()
            };
            output.push_str(&sqlformat::format(
                sql,
                &sqlformat::QueryParams::None,
                &config,
            ));
            offset = statement.bytes.end;
        }
    }
    output.push_str(&text[offset..]);
    output
}
