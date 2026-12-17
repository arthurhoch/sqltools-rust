mod clipboard;
mod column_ui;
mod columns;
mod folding;
mod pairs;
mod split_lines;
mod syntax;
mod tabs;
mod text_ops;

pub(super) use clipboard::ClipboardRing;
pub(super) use split_lines::SplitLines;

use std::{
    ops::Range,
    sync::{Arc, OnceLock},
};

use eframe::egui::{
    self, Align2, Color32, Context, FontDefinitions, FontFamily, FontId, Id, Rect, Response,
    RichText, Sense, Stroke, Ui, ViewportCommand, pos2,
    text::{ByteIndex, CCursor, CCursorRange, LayoutJob, LayoutSection},
    vec2,
};

use crate::script::{self, TokenKind};

use super::{Action, App, Document, accent, bar_frame, workbook::WindowLayout};
use column_ui::ColumnDialog;
use columns::{Align, NumberOptions, Position, Selection};
use folding::{FoldLayout, Folds, VisibleLines};
use text_ops::{
    TAB_SIZE, line_ending, line_parts, line_range, next_tab_stop, transform, transform_at_column,
    word_range,
};

pub(super) const TAB_WIDTH: usize = TAB_SIZE;

pub(super) const FILE_ENCODINGS: &[(crate::workspace::Encoding, &str)] = &[
    (crate::workspace::Encoding::Utf8, "UTF-8"),
    (crate::workspace::Encoding::Utf8Bom, "UTF-8 with BOM"),
    (crate::workspace::Encoding::Utf16Le, "UTF-16 LE with BOM"),
    (crate::workspace::Encoding::Utf16Be, "UTF-16 BE with BOM"),
    (crate::workspace::Encoding::Windows1252, "Windows-1252"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DisplayOption {
    LineNumbers,
    Ruler,
    ColumnMarkers,
    SyntaxGutter,
    IndentGuides,
    VisibleSpaces,
}

impl DisplayOption {
    pub(super) const ITEMS: [(Self, &'static str); 6] = [
        (Self::LineNumbers, "Line Numbers"),
        (Self::Ruler, "Ruler"),
        (Self::ColumnMarkers, "Column Markers"),
        (Self::SyntaxGutter, "Syntax Gutter"),
        (Self::IndentGuides, "Indent Guides"),
        (Self::VisibleSpaces, "Visible Spaces"),
    ];

    pub(super) fn setting(self, settings: &mut crate::workspace::Settings) -> &mut bool {
        match self {
            Self::LineNumbers => &mut settings.line_numbers,
            Self::Ruler => &mut settings.ruler,
            Self::ColumnMarkers => &mut settings.column_marker,
            Self::SyntaxGutter => &mut settings.syntax_gutter,
            Self::IndentGuides => &mut settings.indent_guides,
            Self::VisibleSpaces => &mut settings.visible_spaces,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorCommand {
    SelectWord,
    SelectLine,
    SelectAll,
    DeleteLine,
    SplitLine,
    ScrollUp,
    ScrollCenter,
    ScrollDown,
    FindMatch,
    SelectMatch,
    StreamMode,
    ColumnMode,
    ToggleColumnMode,
    Indent,
    Unindent,
    Untabify,
    TabifyAll,
    TabifyLeading,
    NormalizeKeywords,
    Capitalize,
    InvertCase,
    InsertTimestamp,
    SortLines,
    JoinLines,
    RemoveBlankLines,
    RemoveExcessBlankLines,
    TrimLeading,
    TrimExcess,
    TrimTrailing,
    FillColumn,
    NumberColumn,
    AlignColumnLeft,
    AlignColumnCenter,
    AlignColumnRight,
    SplitEditor,
    FocusOtherPane,
    ToggleFold,
    CollapseFolds,
    ExpandFolds,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Pane {
    #[default]
    Top,
    Bottom,
}

enum ScrollPosition {
    LineUp,
    Center,
    LineDown,
}

impl Pane {
    fn other(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }
}

struct HighlightCache {
    font_size: f32,
    dark: bool,
    pixels_per_point: f32,
    galley: Arc<egui::Galley>,
}

pub(super) struct Editor {
    pub selection: Range<usize>,
    pub caret: usize,
    pub line_column: (usize, usize),
    pub goto: Option<usize>,
    cursor: Option<(Range<usize>, bool)>,
    pane: Pane,
    highlights: Option<HighlightCache>,
    completion: Vec<String>,
    column_completion: bool,
    auto_pairs: pairs::AutoPairs,
    describe_requested: bool,
    columns: Option<Selection>,
    column_dialog: Option<ColumnDialog>,
    column_dialog_error: bool,
    folds: Folds,
    fold_layout: FoldLayout,
    scroll_position: Option<ScrollPosition>,
    scroll_offset: f32,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            selection: 0..0,
            caret: 0,
            line_column: (1, 1),
            goto: None,
            cursor: None,
            pane: Pane::default(),
            highlights: None,
            completion: Vec::new(),
            column_completion: false,
            auto_pairs: pairs::AutoPairs::default(),
            describe_requested: false,
            columns: None,
            column_dialog: None,
            column_dialog_error: false,
            folds: Folds::default(),
            fold_layout: FoldLayout::default(),
            scroll_position: None,
            scroll_offset: 0.0,
        }
    }
}

// GDI positions fixed-pitch characters on whole physical pixels. Change
// the actual font size by the same ratio as the cell, so the galley and
// cursor agree even after hundreds of columns and across syntax runs.
fn editor_font(ui: &Ui, size: f32) -> (FontId, f32) {
    let mut font = FontId::monospace(size);
    let width = ui.fonts_mut(|fonts| fonts.glyph_width(&font, ' ').max(1.0));
    if ui.visuals().dark_mode {
        return (font, width);
    }
    let scale = ui.pixels_per_point();
    let snapped = (width * scale).round().max(1.0) / scale;
    font.size *= snapped / width;
    (font, snapped)
}

impl Editor {
    fn widget_id(&self, id: u64) -> Id {
        Id::unique(("worksheet-text", id, self.pane))
    }

    fn show_pane(
        &mut self,
        ui: &mut Ui,
        id: u64,
        sheet: &mut crate::workspace::Worksheet,
        settings: &crate::workspace::Settings,
        highlights: &mut Option<HighlightCache>,
    ) -> bool {
        super::theme::panel_scrollbars(ui);
        let ruler_rect = settings.ruler.then(|| {
            ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::hover())
                .0
        });
        let font_size = settings.editor_size.clamp(10.0, 30.0);
        let height = ui.available_height();
        let (font, cell_width) = editor_font(ui, font_size);
        // epaint rounds each row to physical pixels before positioning the next.
        // Rounding only the final position drifts by several rows on long files.
        let scale = ui.pixels_per_point();
        let row_height = (syntax::line_height(font_size) * scale).round() / scale;
        let goto = self.goto.take().inspect(|&line| {
            let character = line_offset(&sheet.text, line);
            if self.cursor.is_none() {
                self.cursor = Some((character..character, true));
            }
            self.columns = None;
        });
        self.folds.update(&sheet.text);
        self.folds
            .reveal(goto.unwrap_or(self.line_column.0).saturating_sub(1));
        let text_id = self.widget_id(id);
        let focused = self.column_dialog.is_none() && ui.memory(|memory| memory.has_focus(text_id));
        let mut changed = false;
        if focused {
            self.skip_folded_lines(ui.ctx(), &sheet.text);
            changed = self.handle_editor_input(ui.ctx(), &mut sheet.text, settings);
        }
        if changed {
            self.folds.update(&sheet.text);
        }
        let line_count = sheet.text.bytes().filter(|&byte| byte == b'\n').count() + 1;
        let folded = self.folds.view().cloned();
        let displayed = folded.as_deref().map_or(line_count, VisibleLines::len);
        let visual_line = |line| folded.as_deref().map_or(line, |view| view.visual(line));
        let source_line = |line| folded.as_deref().map_or(line, |view| view.actual(line));
        let mut fold_layout = std::mem::take(&mut self.fold_layout);
        let mut scroll = egui::ScrollArea::both()
            .id_salt(("editor-scroll", id, self.pane))
            .auto_shrink([false, false]);
        if let Some(line) = goto {
            let visual = visual_line(line.saturating_sub(1));
            scroll = scroll.vertical_scroll_offset(visual.saturating_sub(1) as f32 * row_height);
        } else if let Some(position) = self.scroll_position.take() {
            let offset = match position {
                ScrollPosition::LineUp => self.scroll_offset - row_height,
                ScrollPosition::LineDown => self.scroll_offset + row_height,
                ScrollPosition::Center => {
                    visual_line(self.line_column.0.saturating_sub(1)) as f32 * row_height
                        - (height - row_height) / 2.0
                }
            };
            scroll = scroll.vertical_scroll_offset(offset.max(0.0));
        }
        let gutter = if settings.line_numbers {
            // Reserve room for bookmarks, folds and the entire line number
            // even on large documents or with a zoomed editor font.
            let digits = line_count.ilog10() + 1;
            let controls = if settings.syntax_gutter { 24.0 } else { 13.0 };
            (controls + digits as f32 * cell_width + 8.0)
                .ceil()
                .max(45.0)
        } else {
            16.0
        };
        let mut text_left = 0.0;
        let scroll = scroll.show_viewport(ui, |ui, viewport| {
            let start = pos2(ui.clip_rect().left(), ui.cursor().min.y);
            let h = viewport.height().max(row_height * displayed as f32 + 4.0);
            let gutter_rect = Rect::from_min_size(start, vec2(gutter - 1.0, h));
            let gutter_color = if ui.visuals().dark_mode {
                ui.visuals().faint_bg_color
            } else {
                super::theme::CONTROL
            };
            ui.painter().rect_filled(gutter_rect, 0.0, gutter_color);
            if !ui.visuals().dark_mode {
                let y = start.y
                    + 2.0
                    + visual_line(self.line_column.0.saturating_sub(1)) as f32 * row_height;
                let line = Rect::from_min_max(
                    pos2(start.x + gutter, y),
                    pos2(start.x + viewport.width(), y + row_height),
                );
                ui.painter()
                    .rect_filled(line, 0.0, Color32::from_rgb(255, 255, 192));
            }
            ui.painter().vline(
                gutter_rect.right(),
                gutter_rect.y_range(),
                Stroke::new(1.0, ui.visuals().window_stroke.color),
            );
            let color = if ui.visuals().dark_mode {
                ui.visuals().weak_text_color()
            } else {
                Color32::BLACK
            };
            let first_line = (viewport.top() / row_height).floor().max(0.0) as usize;
            let last_line = (viewport.bottom() / row_height).ceil() as usize + 1;
            for visual in first_line..last_line.min(displayed) {
                let line = source_line(visual);
                let y = start.y + 2.0 + visual as f32 * row_height;
                let is_bookmarked = sheet.bookmarks.contains(&(line + 1));
                if is_bookmarked {
                    ui.painter().circle_filled(
                        pos2(start.x + 8.0, y + row_height / 2.0),
                        3.0,
                        accent(ui),
                    );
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
                        font.clone(),
                        color,
                    );
                }
                if settings.syntax_gutter && self.folds.can_fold(line) {
                    let collapsed = self.folds.hidden_count(line);
                    let margin = if settings.line_numbers { 18.0 } else { 8.0 };
                    let position = pos2(start.x + margin, y + row_height / 2.0);
                    ui.painter().text(
                        position,
                        Align2::CENTER_CENTER,
                        if collapsed.is_some() { "+" } else { "−" },
                        FontId::monospace(font_size - 1.0),
                        accent(ui),
                    );
                    if let Some(count) = collapsed {
                        let rect = Rect::from_center_size(position, vec2(8.0, row_height));
                        ui.interact(
                            rect,
                            ui.scope_id().with(("fold", id, self.pane, line)),
                            Sense::hover(),
                        )
                        .on_hover_text(format!("{count} folded lines"));
                    }
                }
            }
            // The gutter scrolls vertically only. Clip text and pointer input at its edge.
            let response = ui.interact(gutter_rect, text_id.with("gutter"), Sense::click());
            let mut text_clip = ui.clip_rect();
            text_clip.min.x = (start.x + gutter).min(text_clip.right());
            ui.set_clip_rect(text_clip);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.allocate_space(vec2(gutter, h));
                if response.clicked()
                    && let Some(position) = response.interact_pointer_pos()
                {
                    let visual =
                        ((position.y - start.y - 2.0) / row_height).floor().max(0.0) as usize;
                    if visual < displayed {
                        let line = source_line(visual);
                        let fold_control = if settings.line_numbers {
                            position.x >= start.x + 12.0 && position.x <= start.x + 24.0
                        } else {
                            position.x <= start.x + 13.0
                        };
                        if settings.syntax_gutter && fold_control && self.folds.can_fold(line) {
                            self.toggle_fold(&sheet.text, line);
                            ui.ctx().request_repaint();
                        } else {
                            toggle_bookmark(&mut sheet.bookmarks, line + 1);
                            changed = true;
                        }
                    }
                }
                ui.add_space(7.0);
                if let Some((range, focus)) = self.cursor.take() {
                    let mut state =
                        egui::TextEdit::load_state(ui.ctx(), text_id).unwrap_or_default();
                    state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(range.end),
                        CCursor::new(range.start),
                    )));
                    state.store(ui.ctx(), text_id);
                    if focus {
                        ui.memory_mut(|memory| memory.request_focus(text_id));
                    }
                }
                let dark = ui.visuals().dark_mode;
                let mut frame_base = None;
                let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
                    let text = text.as_str();
                    let pixels_per_point = ui.ctx().pixels_per_point();
                    let base = if let Some(cache) = highlights
                        && cache.font_size == font_size
                        && cache.dark == dark
                        && cache.pixels_per_point == pixels_per_point
                        && cache.galley.text() == text
                    {
                        Arc::clone(&cache.galley)
                    } else {
                        let job = highlight(text, font.size, row_height, dark);
                        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                        *highlights = Some(HighlightCache {
                            font_size,
                            dark,
                            pixels_per_point,
                            galley: Arc::clone(&galley),
                        });
                        galley
                    };
                    if let Some(visible) = &folded
                        && Arc::ptr_eq(frame_base.get_or_insert_with(|| Arc::clone(&base)), &base)
                    {
                        fold_layout.project(base, visible)
                    } else {
                        base
                    }
                };
                let column_mode = self.columns.is_some();
                let output = ui
                    .scope(|ui| {
                        if column_mode {
                            ui.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
                        } else if !dark {
                            let selection = &mut ui.visuals_mut().selection;
                            selection.bg_fill = Color32::BLACK;
                            selection.stroke.color = Color32::WHITE;
                        }
                        let rows = ((viewport.height() - 4.0) / row_height).max(1.0) as usize;
                        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 2));
                        egui::TextEdit::multiline(&mut sheet.text)
                            .id(text_id)
                            .code_editor()
                            .frame(frame)
                            .font(font.clone())
                            .hint_text("Enter SQL or PL/SQL…")
                            .desired_rows(rows)
                            .desired_width((viewport.width() - gutter - 7.0).max(150.0))
                            .layouter(&mut layouter)
                            .show(ui)
                    })
                    .inner;
                text_left = output.galley_pos.x;
                if settings.classic_layout {
                    ui.set_min_height((displayed + 1) as f32 * row_height + 4.0);
                }
                if settings.classic_layout && displayed < last_line && !output.response.changed() {
                    let end = output.galley_pos + vec2(0.0, output.galley.size().y);
                    ui.painter().text(
                        end,
                        egui::Align2::LEFT_TOP,
                        ">> EOF <<",
                        font.clone(),
                        if dark {
                            ui.visuals().weak_text_color()
                        } else {
                            Color32::from_gray(128)
                        },
                    );
                }
                if !dark && !column_mode && output.response.has_focus() {
                    extend_line_selection(ui, &output);
                }
                paint_whitespace(ui, &output, settings, cell_width);
                if settings.column_marker {
                    ui.painter().vline(
                        text_left + 80.0 * cell_width,
                        gutter_rect.y_range(),
                        Stroke::new(1.0, ui.visuals().window_stroke.color.gamma_multiply(0.35)),
                    );
                }
                if output.response.changed() {
                    sheet.modified = true;
                    self.completion.clear();
                    changed = true;
                    if folded.is_some() {
                        ui.ctx().request_repaint();
                    }
                    if column_mode {
                        self.columns = output.cursor_range.map(|range| {
                            let caret =
                                Position::from_cursor(&sheet.text, range.primary.index.into());
                            Selection {
                                anchor: caret,
                                caret,
                            }
                        });
                    }
                }
                let describe = output.response.clicked_by(egui::PointerButton::Primary)
                    && ui.input(|input| {
                        input.events.iter().any(|event| {
                            matches!(event, egui::Event::PointerButton {
                                button: egui::PointerButton::Primary, pressed: false, modifiers, ..
                            } if modifiers.alt)
                        })
                    });
                if describe && let Some(pointer) = output.response.interact_pointer_pos() {
                    let cursor = output.galley.cursor_from_pos(pointer - output.galley_pos);
                    let byte = script::char_to_byte(&sheet.text, cursor.index.into());
                    self.select_bytes(&sheet.text, byte..byte);
                    self.describe_requested = true;
                    output.response.request_focus();
                } else {
                    self.track_column_pointer(ui, &output, line_count, cell_width, row_height);
                }
                if !describe && let Some(columns) = self.columns {
                    let cursor = columns.caret.cursor(&sheet.text);
                    self.selection = cursor..cursor;
                    self.caret = cursor;
                    self.line_column = (columns.caret.line + 1, columns.caret.column + 1);
                    self.paint_column_selection(ui, &output, columns, cell_width, row_height);
                    let mut state = output.state.clone();
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
                    state.store(ui.ctx(), text_id);
                } else if !describe && let Some(range) = output.cursor_range {
                    let [start, end] = range.sorted_cursors();
                    self.selection = start.index.into()..end.index.into();
                    self.caret = range.primary.index.into();
                    let caret = script::char_to_byte(&sheet.text, self.caret);
                    self.line_column = status_position(&sheet.text[..caret]);
                }
                if let Some(payload) = output
                    .response
                    .dnd_release_payload::<super::panels::GridDrop>()
                    && let Some(pointer) = ui.input(|input| input.pointer.hover_pos())
                {
                    let cursor = output.galley.cursor_from_pos(pointer - output.galley_pos);
                    let position = script::char_to_byte(&sheet.text, cursor.index.into());
                    sheet.text.insert_str(position, &payload.0);
                    let end = position + payload.0.len();
                    self.select_bytes(&sheet.text, end..end);
                    output.response.request_focus();
                    changed = true;
                }
                editor_context(output.response.response, id, self.pane);
            });
        });
        if let Some(mut rect) = ruler_rect {
            ui.painter().rect_filled(rect, 0, ui.visuals().panel_fill);
            rect.min.x += gutter;
            rect.max.x = scroll.inner_rect.right();
            ruler(ui, rect, text_left, cell_width);
        }
        self.scroll_offset = scroll.state.clamped_offset().y;
        self.fold_layout = fold_layout;
        if changed {
            sheet.modified = true;
            self.completion.clear();
        }
        changed
    }

    pub(super) fn select_bytes(&mut self, text: &str, range: Range<usize>) {
        self.select_bytes_with_focus(text, range, true);
    }

    pub(super) fn select_bytes_with_focus(&mut self, text: &str, range: Range<usize>, focus: bool) {
        self.columns = None;
        let start = text[..range.start].chars().count();
        let end = start + text[range.clone()].chars().count();
        self.cursor = Some((start..end, focus));
        self.selection = start..end;
        self.caret = end;
        self.line_column = status_position(&text[..range.end]);
    }

    fn skip_folded_lines(&mut self, context: &Context, text: &str) {
        let Some(view) = self.folds.view() else {
            return;
        };
        let line = self.line_column.0.saturating_sub(1);
        let move_to = context.input_mut(|input| {
            let mut target = None;
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                if modifiers.alt || modifiers.ctrl || modifiers.command {
                    return true;
                }
                let down = match key {
                    egui::Key::ArrowDown => true,
                    egui::Key::ArrowUp => false,
                    _ => return true,
                };
                if let Some(next) = view.adjacent(line, down)
                    && next.abs_diff(line) > 1
                {
                    target = Some((next, modifiers.shift));
                    false
                } else {
                    true
                }
            });
            target
        });
        if let Some((line, extend)) = move_to {
            let anchor = if self.caret == self.selection.start {
                self.selection.end
            } else {
                self.selection.start
            };
            let column = self.line_column.1.saturating_sub(1);
            let width = text.lines().nth(line).map_or(0, |row| row.chars().count());
            let next = line_offset(text, line + 1) + column.min(width);
            let range = if extend { anchor..next } else { next..next };
            self.cursor = Some((range, true));
        }
    }

    pub(super) fn toggle_fold(&mut self, text: &str, line: usize) {
        self.folds.initialize(text);
        if self.folds.toggle(line).is_some() {
            self.move_caret_to_visible_line(text);
        }
    }

    fn move_caret_to_visible_line(&mut self, text: &str) {
        let Some(view) = self.folds.view() else {
            return;
        };
        let line = self.line_column.0.saturating_sub(1);
        let head = view.actual(view.visual(line));
        if line != head {
            let position = script::char_to_byte(text, line_offset(text, head + 1));
            self.select_bytes(text, position..position);
        }
    }

    pub(super) fn selection_mode(&self) -> &'static str {
        if self.columns.is_some() {
            "Sel: Columnar"
        } else {
            "Sel: Stream"
        }
    }

    pub(super) fn column_selection_text(&self, text: &str) -> Option<String> {
        self.columns?.copy(text)
    }

    pub(super) fn column_selection_line(&self) -> Option<usize> {
        let columns = self.columns?;
        (!columns.columns().is_empty()).then(|| columns.rows().start() + 1)
    }

    pub(super) fn column_dialog_open(&self) -> bool {
        self.column_dialog.is_some()
    }

    fn start_columns(&mut self, text: &str) {
        self.folds.expand_all();
        let caret = Position::from_cursor(text, self.caret);
        let anchor = if self.caret == self.selection.start {
            self.selection.end
        } else {
            self.selection.start
        };
        self.columns = Some(Selection {
            anchor: Position::from_cursor(text, anchor),
            caret,
        });
        self.sync_column_cursor(text);
    }

    fn sync_column_cursor(&mut self, text: &str) {
        if let Some(columns) = self.columns {
            let caret = columns.caret.cursor(text);
            self.cursor = Some((caret..caret, true));
            self.selection = caret..caret;
            self.caret = caret;
            self.line_column = (columns.caret.line + 1, columns.caret.column + 1);
        }
    }

    fn handle_tab(&mut self, context: &Context, text: &mut String) -> bool {
        let command = context.input_mut(|input| {
            if consume_exact_key(input, egui::Modifiers::SHIFT, egui::Key::Tab) {
                Some(EditorCommand::Unindent)
            } else if consume_exact_key(input, egui::Modifiers::NONE, egui::Key::Tab) {
                Some(EditorCommand::Indent)
            } else {
                None
            }
        });
        let Some(command) = command else {
            return false;
        };
        let selection = stream_selection(text, &self.selection);
        let (range, value) = if selection.is_empty() && matches!(command, EditorCommand::Indent) {
            let position = Position::from_cursor(text, self.caret);
            let spaces = text_ops::next_tab_stop(position.column) - position.column;
            (selection, " ".repeat(spaces))
        } else {
            let range = line_range(text, selection);
            let value = transform(&text[range.clone()], command);
            (range, value)
        };
        if text[range.clone()] == value {
            return false;
        }
        let start = range.start;
        text.replace_range(range, &value);
        let end = start + value.len();
        let selected = if self.selection.is_empty() {
            end..end
        } else {
            start..end
        };
        self.select_bytes(text, selected);
        true
    }

    fn transform_selection(&mut self, text: &mut String, command: EditorCommand) -> bool {
        use EditorCommand as Command;

        let range = if let Some(columns) = &mut self.columns {
            match command {
                Command::SortLines
                | Command::RemoveBlankLines
                | Command::RemoveExcessBlankLines
                | Command::Indent
                | Command::Unindent => columns.line_bytes(text),
                Command::JoinLines => {
                    let Some(selected) = columns.copy(text) else {
                        return false;
                    };
                    let joined = transform(&selected, command);
                    let mut rows = vec![""; columns.rows().count()];
                    rows[0] = &joined;
                    let changed = columns.replace(text, &rows, true);
                    self.sync_column_cursor(text);
                    return changed;
                }
                _ => {
                    let changed = columns.transform_rows(text, |row, column| {
                        transform_at_column(row, command, column)
                    });
                    self.sync_column_cursor(text);
                    return changed;
                }
            }
        } else {
            let selection = stream_selection(text, &self.selection);
            match command {
                Command::JoinLines if selection.is_empty() => return false,
                Command::JoinLines => selection,
                Command::Capitalize | Command::InvertCase if selection.is_empty() => {
                    word_range(text, script::char_to_byte(text, self.caret))
                }
                Command::Capitalize | Command::InvertCase => selection,
                Command::Indent | Command::Unindent => line_range(text, selection),
                _ if selection.is_empty() => 0..text.len(),
                _ => line_range(text, selection),
            }
        };
        let value = transform(&text[range.clone()], command);
        if text[range.clone()] == value {
            return false;
        }
        let start = range.start;
        text.replace_range(range, &value);
        self.select_bytes(text, start..start + value.len());
        true
    }
}

// The original editor fills the remainder of each selected line through its
// newline. egui already paints the selected glyphs, including partial rows.
fn extend_line_selection(ui: &Ui, output: &egui::text_edit::TextEditOutput) {
    let Some(range) = output.cursor_range.filter(|range| !range.is_empty()) else {
        return;
    };
    let [start, end] = range
        .sorted_cursors()
        .map(|cursor| output.galley.layout_from_cursor(cursor).row);
    // The TextEdit clip ends at the widest line when the sheet is narrow.
    // The scroll viewport still extends to the right of that line.
    let clip = ui.clip_rect();
    let rows = &output.galley.rows[start..end];
    let first = rows.partition_point(|row| output.galley_pos.y + row.rect().bottom() < clip.top());
    for row in rows[first..]
        .iter()
        .take_while(|row| output.galley_pos.y + row.pos.y < clip.bottom())
    {
        let text = row.rect().translate(output.galley_pos.to_vec2());
        if row.ends_with_newline && text.right() < clip.right() {
            let tail = Rect::from_min_max(text.right_top(), pos2(clip.right(), text.bottom()));
            ui.painter()
                .rect_filled(clip.intersect(tail), 0.0, Color32::BLACK);
        }
    }
}

fn paint_whitespace(
    ui: &Ui,
    output: &egui::text_edit::TextEditOutput,
    settings: &crate::workspace::Settings,
    cell_width: f32,
) {
    if !(settings.indent_guides || settings.visible_spaces) {
        return;
    }
    let painter = ui.painter();
    let clip = painter.clip_rect();
    let visible = clip.translate(-output.galley_pos.to_vec2());
    let rows = &output.galley.rows;
    let first = rows.partition_point(|row| row.rect().bottom() < visible.top());
    let color = ui.visuals().weak_text_color().gamma_multiply(0.65);
    let mut guides = egui::Mesh::default();
    let pixel = 1.0 / ui.pixels_per_point();
    for row in rows[first..]
        .iter()
        .take_while(|row| row.pos.y <= visible.bottom())
        .filter(|row| row.size.y > 0.0)
    {
        let origin = output.galley_pos + row.pos.to_vec2();
        let center_y = origin.y + row.size.y * 0.58;
        if settings.indent_guides {
            let indent = row
                .glyphs
                .iter()
                .take_while(|glyph| matches!(glyph.chr, ' ' | '\t'))
                .take_while(|glyph| origin.x + glyph.pos.x < clip.right())
                .last()
                .map_or(0.0, |glyph| glyph.max_x());
            let step = cell_width * TAB_WIDTH as f32;
            let mut offset = ((clip.left() - origin.x).max(0.0) / step).ceil() * step;
            offset = offset.max(step);
            while offset < indent {
                let x = origin.x + offset;
                if ui.visuals().dark_mode {
                    painter.vline(x, origin.y..=origin.y + row.size.y, Stroke::new(1.0, color));
                } else {
                    // Batch the dotted guides for all visible rows in one mesh.
                    let mut y = origin.y;
                    while y < origin.y + row.size.y - pixel / 2.0 {
                        guides.add_colored_rect(
                            Rect::from_min_size(pos2(x, y), vec2(pixel, pixel)),
                            color,
                        );
                        y += 2.0 * pixel;
                    }
                }
                offset += step;
            }
        }
        if settings.visible_spaces {
            let glyphs = &row.glyphs;
            let left = glyphs.partition_point(|glyph| origin.x + glyph.max_x() < clip.left());
            for glyph in glyphs[left..]
                .iter()
                .take_while(|glyph| origin.x + glyph.pos.x < clip.right())
            {
                let x = origin.x + glyph.pos.x;
                if glyph.chr == ' ' {
                    painter.circle_filled(
                        pos2(x + glyph.advance_width / 2.0, center_y),
                        0.85,
                        color,
                    );
                } else if glyph.chr == '\t' && glyph.advance_width >= 4.0 {
                    painter.arrow(
                        pos2(x + 1.0, center_y),
                        vec2(glyph.advance_width - 2.0, 0.0),
                        Stroke::new(0.8, color),
                    );
                }
            }
        }
    }
    if !guides.is_empty() {
        painter.add(guides);
    }
}

fn status_position(prefix: &str) -> (usize, usize) {
    let line = prefix.bytes().filter(|&byte| byte == b'\n').count() + 1;
    let column = prefix
        .rsplit('\n')
        .next()
        .map_or(1, |last| last.chars().count() + 1);
    (line, column)
}

pub(super) fn consume_exact_key(
    input: &mut egui::InputState,
    modifiers: egui::Modifiers,
    key: egui::Key,
) -> bool {
    let count = input.events.len();
    input.events.retain(|event| {
        !matches!(event, egui::Event::Key { key: pressed_key, pressed: true, modifiers: pressed, .. }
            if *pressed_key == key && pressed.matches_exact(modifiers))
    });
    input.events.len() != count
}

fn editor_context(response: Response, document: u64, pane: Pane) {
    response.context_menu(|menu| {
        for (group, entries) in [
            &[("Undo", Action::Undo), ("Redo", Action::Redo)][..],
            &[
                ("Cut", Action::Cut),
                ("Copy", Action::Copy),
                ("Paste", Action::Paste),
            ],
            &[("Select All", Action::Editor(EditorCommand::SelectAll))],
            &[
                ("Find / Replace…", Action::Find),
                ("Format SQL", Action::Format),
                ("File Settings…", Action::FileSettings),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            if group > 0 {
                menu.separator();
            }
            for &(title, action) in entries {
                if menu.button(title).clicked() {
                    response.request_focus();
                    menu.ctx().data_mut(|data| {
                        data.insert_temp(
                            Id::unique("worksheet-context-action"),
                            Some((document, pane, action)),
                        );
                    });
                    menu.ctx().request_repaint();
                    menu.close();
                }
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

fn tab_fonts() -> &'static [FontFamily; TAB_SIZE] {
    static FAMILIES: OnceLock<[FontFamily; TAB_SIZE]> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        std::array::from_fn(|index| FontFamily::Name(format!("SQLTools Tab {}", index + 1).into()))
    })
}

pub(super) fn install_tab_fonts(fonts: &mut FontDefinitions) {
    // Epaint fixes the tab width per font, so each possible tab advance has its own family.
    let monospace = fonts.families[&FontFamily::Monospace].clone();
    for (index, family) in tab_fonts().iter().enumerate() {
        let width = index + 1;
        let mut names = Vec::with_capacity(monospace.len());
        for name in &monospace {
            let mut data = fonts.font_data[name].as_ref().clone();
            data.tweak.tab_size = width as f32;
            let alias = format!("{name} tab {width}");
            fonts.font_data.insert(alias.clone(), Arc::new(data));
            names.push(alias);
        }
        fonts.families.insert(family.clone(), names);
    }
}

fn highlight(text: &str, size: f32, row_height: f32, dark: bool) -> LayoutJob {
    let mut job = LayoutJob {
        text: text.into(),
        first_row_min_height: row_height,
        ..LayoutJob::default()
    };
    job.wrap.max_width = f32::INFINITY;
    for token in script::tokens(text) {
        let word = &text[token.bytes.clone()];
        let mut format = syntax::format(token.kind, word, size, dark);
        format.line_height = Some(row_height);
        if let Some(previous) = job.sections.last_mut()
            && previous.format == format
        {
            previous.byte_range.end = ByteIndex(token.bytes.end);
        } else {
            job.sections.push(LayoutSection::new(
                ByteIndex(token.bytes.start)..ByteIndex(token.bytes.end),
                format,
            ));
        }
    }
    if text.as_bytes().contains(&b'\t') {
        layout_tabs(&mut job);
    }
    job
}

fn layout_tabs(job: &mut LayoutJob) {
    let mut column = 0;
    for section in std::mem::take(&mut job.sections) {
        let range = section.byte_range.start.0..section.byte_range.end.0;
        let mut start = range.start;
        for (offset, character) in job.text[range.clone()].char_indices() {
            match character {
                '\n' => column = 0,
                '\r' => {}
                '\t' => {
                    let at = range.start + offset;
                    if start < at {
                        job.sections.push(LayoutSection {
                            byte_range: ByteIndex(start)..ByteIndex(at),
                            ..section.clone()
                        });
                    }
                    let next_column = next_tab_stop(column);
                    let mut format = section.format.clone();
                    format.font_id.family = tab_fonts()[next_column - column - 1].clone();
                    job.sections
                        .push(LayoutSection::new(ByteIndex(at)..ByteIndex(at + 1), format));
                    column = next_column;
                    start = at + 1;
                }
                _ => column += 1,
            }
        }
        if start < range.end {
            job.sections.push(LayoutSection {
                byte_range: ByteIndex(start)..ByteIndex(range.end),
                ..section
            });
        }
    }
}

impl App {
    pub(super) fn apply_editor_context(&mut self, context: &Context) {
        let pending = context.data_mut(|data| {
            data.remove_temp::<Option<(u64, Pane, Action)>>(Id::unique("worksheet-context-action"))
                .flatten()
        });
        let Some((id, pane, action)) = pending else {
            return;
        };
        let Some(index) = self.documents.iter().position(|document| document.id == id) else {
            return;
        };
        self.activate_document(index);
        let document = self.document_mut();
        if document.editor.pane != pane {
            let Some(split) = document.split_editor.as_mut() else {
                return;
            };
            std::mem::swap(&mut document.editor, split);
        }
        document.focus_editor(context);
        self.action(action, context);
    }

    pub(super) fn editor_panel(&mut self, ui: &mut Ui) {
        let first_output = ui.ctx().output(|output| output.commands.len());
        self.worksheet_tabs(ui);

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
                let range = if doc.editor.column_completion {
                    column_completion_range(&doc.sheet.text, doc.editor.caret)
                } else {
                    completion_range(&doc.sheet.text, doc.editor.caret)
                };
                replace_range(doc, range, &text);
                self.dirty_snapshot = true;
            }
        }
        if self.workbook.layout == WindowLayout::Tabbed {
            self.dirty_snapshot |=
                self.documents[self.active].show_editor(ui, &self.preferences.settings, true);
        } else {
            self.arranged_editor(ui);
        }
        if std::mem::take(&mut self.document_mut().editor.describe_requested) {
            self.object_at_cursor(Action::FindObject, ui.ctx());
        }
        self.clipboard.record_copies(ui.ctx(), first_output);
    }

    pub(super) fn edit_menu(&mut self, ui: &mut Ui, context: &Context) {
        use EditorCommand as Command;
        self.menu_entries(
            ui,
            context,
            &[("Undo", Action::Undo), ("Redo", Action::Redo)],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Cut", Action::Cut),
                ("Copy", Action::Copy),
                ("Paste", Action::Paste),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Cut Bookmarked Lines", Action::CutBookmarks),
                ("Copy Bookmarked Lines", Action::CopyBookmarks),
                ("Duplicate Line or Selection", Action::Duplicate),
                ("Paste from Clipboard Ring", Action::PasteRing),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Delete Line", Action::Editor(Command::DeleteLine)),
                ("Delete Bookmarked Lines", Action::DeleteBookmarks),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Select Word", Action::Editor(Command::SelectWord)),
                ("Select Line", Action::Editor(Command::SelectLine)),
                ("Select All", Action::Editor(Command::SelectAll)),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Scroll Up", Action::Editor(Command::ScrollUp)),
                ("Scroll to Center", Action::Editor(Command::ScrollCenter)),
                ("Scroll Down", Action::Editor(Command::ScrollDown)),
                ("Find / Replace…", Action::Find),
            ],
        );
    }

    pub(super) fn text_menu(&mut self, ui: &mut Ui, context: &Context) {
        use EditorCommand as Command;
        self.menu_entries(
            ui,
            context,
            &[
                ("Stream Selection", Action::Editor(Command::StreamMode)),
                ("Column Selection", Action::Editor(Command::ColumnMode)),
                (
                    "Toggle Selection Mode",
                    Action::Editor(Command::ToggleColumnMode),
                ),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Indent Selection", Action::Editor(Command::Indent)),
                ("Unindent Selection", Action::Editor(Command::Unindent)),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Untabify Selection", Action::Editor(Command::Untabify)),
                ("Tabify Selection (All)", Action::Editor(Command::TabifyAll)),
                (
                    "Tabify Selection (Leading)",
                    Action::Editor(Command::TabifyLeading),
                ),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                (
                    "Normalize Keywords",
                    Action::Editor(Command::NormalizeKeywords),
                ),
                ("Lowercase", Action::Lower),
                ("Uppercase", Action::Upper),
                ("Capitalize", Action::Editor(Command::Capitalize)),
                ("Invert Case", Action::Editor(Command::InvertCase)),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Comment / Uncomment", Action::Comment),
                ("Expand Template", Action::Complete),
                ("Datetime Stamp", Action::Editor(Command::InsertTimestamp)),
                ("Open File Under Cursor", Action::OpenUnderCursor),
            ],
        );
        self.template_menu(ui);
        ui.separator();
        for (option, label) in DisplayOption::ITEMS {
            let checked = *option.setting(&mut self.preferences.settings);
            self.menu_toggle(ui, context, label, Action::ToggleDisplay(option), checked);
        }
    }

    pub(super) fn text_format_menu(&mut self, ui: &mut Ui, context: &Context) {
        use EditorCommand as Command;
        self.menu_entries(
            ui,
            context,
            &[("Sort Lines", Action::Editor(Command::SortLines))],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Insert/Fill Columns…", Action::Editor(Command::FillColumn)),
                ("Insert Number…", Action::Editor(Command::NumberColumn)),
                (
                    "Column Left Justify",
                    Action::Editor(Command::AlignColumnLeft),
                ),
                (
                    "Column Center Justify",
                    Action::Editor(Command::AlignColumnCenter),
                ),
                (
                    "Column Right Justify",
                    Action::Editor(Command::AlignColumnRight),
                ),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Join Lines", Action::Editor(Command::JoinLines)),
                ("Split Lines…", Action::Editor(Command::SplitLine)),
                (
                    "Remove Blank Lines",
                    Action::Editor(Command::RemoveBlankLines),
                ),
                (
                    "Remove Excessive Blank Lines",
                    Action::Editor(Command::RemoveExcessBlankLines),
                ),
            ],
        );
        ui.separator();
        self.menu_entries(
            ui,
            context,
            &[
                ("Trim Leading Spaces", Action::Editor(Command::TrimLeading)),
                ("Trim Excessive Spaces", Action::Editor(Command::TrimExcess)),
                (
                    "Trim Trailing Spaces",
                    Action::Editor(Command::TrimTrailing),
                ),
            ],
        );
    }

    pub(super) fn editor_command(&mut self, command: EditorCommand, context: &Context) {
        use EditorCommand as Command;

        if matches!(command, Command::SplitLine) {
            self.open_split_lines();
            return;
        }
        let results_visible = self.show_results;
        let document = self.document_mut();
        if matches!(command, Command::SplitEditor) {
            document.toggle_split(context);
            return;
        }
        if matches!(command, Command::FocusOtherPane) {
            if let Some(other) = &mut document.split_editor {
                let highlights = document.editor.highlights.take();
                std::mem::swap(&mut document.editor, other);
                document.editor.highlights = highlights;
                context.memory_mut(|memory| {
                    memory.request_focus(document.editor.widget_id(document.id))
                });
            } else if results_visible && let Some(grid) = document.results.grid_focus_target() {
                if document.editor_focused(context) {
                    context.memory_mut(|memory| memory.request_focus(grid));
                } else {
                    document.focus_editor(context);
                }
            }
            return;
        }
        let text = &mut document.sheet.text;
        let editor = &mut document.editor;
        let selection = stream_selection(text, &editor.selection);
        let at = script::char_to_byte(text, editor.caret);
        let mut changed = false;
        match command {
            Command::ToggleFold => editor.toggle_fold(text, editor.line_column.0.saturating_sub(1)),
            Command::CollapseFolds => {
                editor.folds.initialize(text);
                editor.folds.collapse_all();
                editor.columns = None;
                editor.move_caret_to_visible_line(text);
            }
            Command::ExpandFolds => editor.folds.expand_all(),
            Command::StreamMode => {
                editor.columns = None;
            }
            Command::ColumnMode => {
                if editor.columns.is_none() {
                    editor.start_columns(text);
                }
            }
            Command::ToggleColumnMode => {
                if editor.columns.take().is_none() {
                    editor.start_columns(text);
                }
            }
            Command::SelectWord => editor.select_bytes(text, word_range(text, at)),
            Command::SelectLine => editor.select_bytes(text, line_range(text, at..at)),
            Command::SelectAll => editor.select_bytes(text, 0..text.len()),
            Command::DeleteLine => {
                let range = line_range(text, at..at);
                if !range.is_empty() {
                    let first = range.start;
                    text.replace_range(range, "");
                    editor.select_bytes(text, first..first);
                    changed = true;
                }
            }
            Command::ScrollUp => editor.scroll_position = Some(ScrollPosition::LineUp),
            Command::ScrollCenter => editor.scroll_position = Some(ScrollPosition::Center),
            Command::ScrollDown => editor.scroll_position = Some(ScrollPosition::LineDown),
            Command::FindMatch | Command::SelectMatch => {
                let Some(found) = script::matching_token(text, at) else {
                    self.notice("Matching token not found.");
                    return;
                };
                let range = if matches!(command, Command::SelectMatch) {
                    found.selection
                } else {
                    found.target..found.target
                };
                editor.select_bytes(text, range);
                editor.goto = Some(editor.line_column.0);
                self.dirty_snapshot = true;
                self.notice("Match found.");
                return;
            }
            Command::FillColumn | Command::NumberColumn => {
                if editor.columns.is_none() {
                    editor.start_columns(text);
                }
                editor.column_dialog = Some(match command {
                    Command::FillColumn => ColumnDialog::Fill {
                        value: String::new(),
                        focus: true,
                    },
                    _ => ColumnDialog::Number(NumberOptions::default()),
                });
            }
            Command::AlignColumnLeft | Command::AlignColumnCenter | Command::AlignColumnRight => {
                if editor.columns.is_none() && !selection.is_empty() {
                    editor.start_columns(text);
                }
                if let Some(columns) = &mut editor.columns {
                    let align = match command {
                        Command::AlignColumnLeft => Align::Left,
                        Command::AlignColumnCenter => Align::Center,
                        _ => Align::Right,
                    };
                    changed = columns.align(text, align);
                    editor.sync_column_cursor(text);
                }
            }
            Command::InsertTimestamp => {
                let stamp = time::OffsetDateTime::now_local()
                    .unwrap()
                    .format(&time::macros::format_description!(
                        "[day].[month].[year] [hour]:[minute]"
                    ))
                    .unwrap();
                if let Some(columns) = &mut editor.columns {
                    changed = columns.replace(text, &[&stamp], false);
                    editor.sync_column_cursor(text);
                } else {
                    let end = selection.start + stamp.len();
                    text.replace_range(selection, &stamp);
                    editor.select_bytes(text, end..end);
                    changed = true;
                }
            }
            _ => changed = editor.transform_selection(text, command),
        }
        if !document.editor.column_dialog_open() {
            context
                .memory_mut(|memory| memory.request_focus(document.editor.widget_id(document.id)));
        }
        if changed {
            document.sheet.modified = true;
            self.dirty_snapshot = true;
        }
    }

    pub(super) fn encoding_menu(&mut self, ui: &mut Ui) {
        ui.menu_button("Convert to Encoding", |ui| self.encoding_choices(ui));
    }

    pub(super) fn encoding_choices(&mut self, ui: &mut Ui) {
        for &(encoding, label) in FILE_ENCODINGS {
            if ui
                .selectable_value(&mut self.document_mut().sheet.encoding, encoding, label)
                .changed()
            {
                self.document_mut().sheet.modified = true;
                self.dirty_snapshot = true;
                ui.close();
            }
        }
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
                if ui
                    .button(&template.name)
                    .on_hover_ui(|ui| {
                        ui.set_max_width(460.0);
                        let mut excerpt: String = template.text.chars().take(1000).collect();
                        if excerpt.len() < template.text.len() {
                            excerpt.push('…');
                        }
                        ui.monospace(excerpt);
                    })
                    .clicked()
                {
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
        let format_options = self.preferences.settings.formatting;
        let document = self.document_mut();
        let command = match action {
            Action::Cut => Some(ViewportCommand::RequestCut),
            Action::Copy => Some(ViewportCommand::RequestCopy),
            Action::Paste => Some(ViewportCommand::RequestPaste),
            _ => None,
        };
        if let Some(command) = command {
            context
                .memory_mut(|memory| memory.request_focus(document.editor.widget_id(document.id)));
            context.send_viewport_cmd(command);
            return;
        }
        if matches!(action, Action::Undo | Action::Redo) {
            context
                .memory_mut(|memory| memory.request_focus(document.editor.widget_id(document.id)));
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
        let selection = stream_selection(text, &document.editor.selection);
        let at = script::char_to_byte(text, document.editor.caret);
        let line = line_range(text, selection.clone());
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
                if let Some(columns) = &mut document.editor.columns {
                    if let Some(source) = columns.copy(text) {
                        let formatted = script::format_sql_with_options(&source, format_options);
                        if formatted != source {
                            let mut rows = formatted.lines().collect::<Vec<_>>();
                            let available = columns.rows().count();
                            if rows.len() > available {
                                self.notice(
                                    "Formatting needs more rows. Select the SQL in stream mode.",
                                );
                                return;
                            }
                            rows.resize(available, "");
                            if columns.replace(&mut document.sheet.text, &rows, true) {
                                document.editor.sync_column_cursor(&document.sheet.text);
                                document.sheet.modified = true;
                            }
                        }
                    }
                } else {
                    let (range, formatted) = if selection.is_empty() {
                        (
                            0..text.len(),
                            script::format_sql_with_options(text, format_options),
                        )
                    } else {
                        let formatted = script::format_sql_selection_with_options(
                            text,
                            selection.clone(),
                            format_options,
                        );
                        (selection, formatted)
                    };
                    if formatted != text[range.clone()] {
                        replace_range(document, range, &formatted);
                    }
                }
            }
            Action::Upper | Action::Lower => {
                let change_case = |part: &str| match action {
                    Action::Upper => part.to_uppercase(),
                    _ => part.to_lowercase(),
                };
                if let Some(columns) = document.editor.columns {
                    if columns.transform_rows(&mut document.sheet.text, |row, _| change_case(row)) {
                        document.editor.sync_column_cursor(&document.sheet.text);
                        document.sheet.modified = true;
                    }
                } else {
                    let range = if selection.is_empty() {
                        word_range(text, at)
                    } else {
                        selection
                    };
                    let normalized = change_case(&text[range.clone()]);
                    if text[range.clone()] != normalized {
                        replace_range(document, range, &normalized);
                    }
                }
            }
            Action::Duplicate => {
                let (range, snippet) = if selection.is_empty() {
                    let content = &text[line.clone()];
                    let snippet = if content.ends_with('\n') {
                        content.to_owned()
                    } else {
                        format!("{}{content}", line_ending(text))
                    };
                    (line.end..line.end, snippet)
                } else {
                    (selection.end..selection.end, text[selection].into())
                };
                replace_range(document, range, &snippet);
            }
            Action::Comment => {
                let line = document
                    .editor
                    .columns
                    .map_or(line, |columns| columns.line_bytes(text));
                let source = &text[line.clone()];
                let uncomment = source
                    .split_inclusive('\n')
                    .all(|line| line.trim_start().starts_with("--") || line.trim().is_empty());
                let changed = source
                    .split_inclusive('\n')
                    .map(|line| {
                        let (line, ending) = line_parts(line);
                        let content = line.trim_start_matches([' ', '\t']);
                        let indentation = &line[..line.len() - content.len()];
                        if let Some(rest) = content.strip_prefix("--").filter(|_| uncomment) {
                            format!(
                                "{indentation}{}{ending}",
                                rest.strip_prefix(' ').unwrap_or(rest)
                            )
                        } else if !uncomment && !content.is_empty() {
                            format!("{indentation}-- {content}{ending}")
                        } else {
                            format!("{line}{ending}")
                        }
                    })
                    .collect::<String>();
                if changed != source {
                    replace_range(document, line, &changed);
                }
            }
            _ => return,
        }
        context.memory_mut(|memory| memory.request_focus(document.editor.widget_id(document.id)));
        self.dirty_snapshot = true;
    }

    fn complete(&mut self) {
        if self.lookup_column_completions() {
            return;
        }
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
            self.document_mut().editor.column_completion = false;
        }
    }
}

impl Document {
    pub(super) fn set_column_completions<'a>(&mut self, names: impl Iterator<Item = &'a str>) {
        let text = &self.sheet.text;
        let at = script::char_to_byte(text, self.editor.caret);
        let range = column_completion_range(text, self.editor.caret);
        let raw = &text[range.start..at.min(range.end)];
        let quoted = raw.starts_with('"');
        let prefix = if quoted {
            let raw = &raw[1..];
            let raw = if at >= range.end {
                raw.strip_suffix('"').unwrap_or(raw)
            } else {
                raw
            };
            raw.replace("\"\"", "\"")
        } else {
            raw.to_uppercase()
        };
        let mut seen = std::collections::HashSet::new();
        self.editor.column_completion = true;
        self.editor.completion = names
            .filter(|name| {
                !name.is_empty()
                    && (if quoted {
                        name.starts_with(&prefix)
                    } else {
                        name.to_uppercase().starts_with(&prefix)
                    })
                    && seen.insert(*name)
            })
            .map(|name| {
                if !quoted
                    && !script::is_keyword(name)
                    && name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
                    && name.bytes().all(|byte| {
                        byte.is_ascii_uppercase()
                            || byte.is_ascii_digit()
                            || matches!(byte, b'_' | b'$' | b'#')
                    })
                {
                    name.to_owned()
                } else {
                    crate::oracle::quote_identifier(name)
                }
            })
            .take(20)
            .collect();
    }

    pub(super) fn selected_search_text(&self) -> Option<String> {
        let text = &self.sheet.text;
        let source = self.editor.column_selection_text(text);
        let range = stream_selection(text, &self.editor.selection);
        let range = if range.is_empty() {
            word_range(text, script::char_to_byte(text, self.editor.caret))
        } else {
            range
        };
        source
            .as_deref()
            .unwrap_or(&text[range])
            .lines()
            .next()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
    }

    pub(super) fn focus_editor(&self, context: &Context) {
        context.memory_mut(|memory| memory.request_focus(self.editor.widget_id(self.id)));
    }

    pub(super) fn editor_focused(&self, context: &Context) -> bool {
        context.memory(|memory| memory.has_focus(self.editor.widget_id(self.id)))
    }

    pub(super) fn show_editor(
        &mut self,
        ui: &mut Ui,
        settings: &crate::workspace::Settings,
        show_dialog: bool,
    ) -> bool {
        let mut highlights = self.editor.highlights.take();
        let edited = if let Some(inactive) = &mut self.split_editor {
            let (upper, lower) = if self.editor.pane == Pane::Top {
                (&mut self.editor, &mut *inactive)
            } else {
                (&mut *inactive, &mut self.editor)
            };
            let height = ui.available_height().max(0.0);
            let lower_bound = 65.0_f32.min(height * 0.33);
            let upper_edited = egui::Panel::top(("worksheet-split", self.id))
                .resizable(true)
                .size_range(lower_bound..=(height - lower_bound).max(lower_bound))
                .default_size(height * 0.5)
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    upper.show_pane(ui, self.id, &mut self.sheet, settings, &mut highlights)
                })
                .inner;
            let lower_edited =
                lower.show_pane(ui, self.id, &mut self.sheet, settings, &mut highlights);
            if ui.memory(|memory| memory.has_focus(inactive.widget_id(self.id))) {
                std::mem::swap(&mut self.editor, inactive);
            }
            upper_edited || lower_edited
        } else {
            self.editor
                .show_pane(ui, self.id, &mut self.sheet, settings, &mut highlights)
        };
        self.editor.highlights = highlights;
        let column_edited = show_dialog
            && self
                .editor
                .show_column_dialog(ui.ctx(), &mut self.sheet.text);
        self.sheet.modified |= column_edited;
        if self.split_editor.is_some() && (edited || column_edited) {
            ui.ctx().request_repaint();
        }
        edited || column_edited
    }
}

impl super::Document {
    fn toggle_split(&mut self, context: &Context) {
        let active_id = self.editor.widget_id(self.id);
        if self.split_editor.take().is_none() {
            let second = Editor {
                pane: self.editor.pane.other(),
                selection: self.editor.selection.clone(),
                caret: self.editor.caret,
                line_column: self.editor.line_column,
                ..Editor::default()
            };
            // Cloning the widget state shares undo history; each pane stores its own cursor.
            let state = egui::TextEdit::load_state(context, active_id).unwrap_or_default();
            state.store(context, second.widget_id(self.id));
            self.split_editor = Some(second);
        }
        context.memory_mut(|memory| memory.request_focus(active_id));
    }
}

fn ruler(ui: &Ui, rect: Rect, text_left: f32, step: f32) {
    let painter = ui.painter().with_clip_rect(rect);
    let stroke = Stroke::new(1.0, ui.visuals().weak_text_color());
    painter.hline(rect.x_range(), rect.bottom() - 0.5, stroke);
    let first = ((rect.left() - text_left) / step).floor().max(0.0) as usize;
    let end = ((rect.right() - text_left) / step).ceil().max(0.0) as usize;
    for column in first..end {
        let x = text_left + column as f32 * step;
        let height = if column.is_multiple_of(5) { 5.0 } else { 3.0 };
        painter.vline(x, rect.bottom() - height..=rect.bottom(), stroke);
        if column.is_multiple_of(10) {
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

fn column_completion_range(text: &str, caret: usize) -> Range<usize> {
    let at = script::char_to_byte(text, caret);
    let Some(statement) = script::at_cursor(text, at) else {
        return at..at;
    };
    let start = statement.bytes.start;
    for token in script::tokens(statement.text(text)) {
        let range = start + token.bytes.start..start + token.bytes.end;
        if range.start >= at {
            break;
        }
        if at <= range.end && matches!(token.kind, TokenKind::Word | TokenKind::Identifier) {
            return range;
        }
    }
    at..at
}

pub(super) fn stream_selection(text: &str, selection: &Range<usize>) -> Range<usize> {
    script::char_to_byte(text, selection.start)..script::char_to_byte(text, selection.end)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_highlighting_distinguishes_functions_sql_plsql_and_quoted_names() {
        let text = "SeLeCt nvl(:cidade, 'São Paulo'), CHR(10) AS \"NVL\" FROM dual ORDER BY x DESC; -- SELECT";
        let job = highlight(text, 12.0, 16.0, false);
        let navy = Color32::from_rgb(0, 0, 128);
        let green = Color32::from_rgb(0, 128, 0);
        for (token, color, underlined, bold) in [
            ("SeLeCt", navy, true, false),
            ("nvl", Color32::BLUE, true, false),
            ("CHR", Color32::BLUE, true, false),
            ("DESC", navy, false, false),
            ("dual", Color32::BLACK, false, false),
            ("\"NVL\"", Color32::BLACK, false, false),
            (":cidade", Color32::RED, false, true),
            ("'São Paulo'", green, false, false),
            ("10", green, false, true),
            (";", Color32::BLUE, false, false),
            ("-- SELECT", Color32::from_gray(128), false, false),
        ] {
            let at = ByteIndex(text.find(token).unwrap());
            let section = job
                .sections
                .iter()
                .find(|s| s.byte_range.contains(&at))
                .unwrap();
            let format = &section.format;
            assert_eq!(format.color, color, "{token}");
            assert_eq!(format.underline.width > 0.0, underlined, "{token}");
            assert_eq!(
                format.font_id.family != FontId::monospace(12.0).family,
                bold,
                "{token}"
            );
        }
    }

    #[test]
    fn dark_sql_keeps_its_own_keyword_and_bind_colours() {
        let sql = syntax::format(TokenKind::Word, "SELECT", 15.0, true);
        let bind = syntax::format(TokenKind::Bind, ":id", 15.0, true);
        assert_eq!(sql.color, Color32::from_rgb(136, 180, 252));
        assert_eq!(sql.underline.color, sql.color);
        assert_eq!(bind.color, Color32::from_rgb(218, 165, 239));
        assert_eq!(bind.font_id, FontId::monospace(15.0));
    }

    #[test]
    fn only_selected_newlines_fill_the_remainder_of_the_viewport() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let settings = crate::workspace::Settings::default();
        let text = "select 1\nfrom dual";
        app.document_mut().sheet.text = text.into();
        for (end, expected) in [(8, 0), (9, 1), (text.len(), 1)] {
            app.document_mut().editor.select_bytes(text, 0..end);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 280.0))),
                ..Default::default()
            };
            let mut frame = context.run_ui(input, |ui| {
                app.document_mut().show_editor(ui, &settings, false);
            });
            frame.textures_delta.clear();
            let tails = frame
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(&shape.shape, egui::Shape::Rect(rect)
                    if rect.fill == Color32::BLACK && rect.rect.width() > 450.0
                    && rect.rect.right() > 600.0 && shape.clip_rect.right() > 600.0)
                })
                .count();
            assert_eq!(tails, expected, "selection 0..{end}");
        }
    }

    #[test]
    fn gutter_and_end_marker_follow_the_laid_out_text_at_different_scales() {
        for scale in [1.0, 1.25, 1.5] {
            let context = Context::default();
            let mut app = App::initialize(&context, None, Vec::new());
            let text = "select 1 from dual;\n".repeat(80);
            app.document_mut().sheet.text = text.clone();
            let settings = crate::workspace::Settings {
                classic_layout: true,
                ruler: false,
                ..Default::default()
            };
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(540.0, 2000.0))),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let mut frame = context.run_ui(input, |ui| {
                app.document_mut().show_editor(ui, &settings, false);
            });
            frame.textures_delta.clear();
            let find = |label: &str| {
                frame
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(run) if run.galley.text() == label => Some(run),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing text at scale {scale}"))
            };
            let sheet = find(&text);
            let step = sheet.galley.rows[1].pos.y - sheet.galley.rows[0].pos.y;
            assert!((step - 16.0).abs() < 0.01, "line height at {scale}: {step}");
            let last = sheet.pos.y + sheet.galley.rows[80].pos.y;
            assert!((find("81").pos.y - last).abs() <= 1.0, "gutter at {scale}");
            assert!((find(">> EOF <<").pos.y - sheet.pos.y - sheet.galley.size().y).abs() <= 1.0);
        }
    }

    #[test]
    fn horizontal_scrolling_moves_the_ruler_but_keeps_line_numbers_in_place() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.document_mut().sheet.text = "x".repeat(300);
        let settings = crate::workspace::Settings {
            line_numbers: true,
            ruler: true,
            ..Default::default()
        };
        let mut render = |delta| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(560.0, 260.0))),
                events: vec![egui::Event::PointerMoved(pos2(200.0, 90.0))],
                ..Default::default()
            };
            let mut frame = context.run_ui(input, |ui| {
                ui.input_mut(|input| input.smooth_scroll_delta.x = delta);
                app.document_mut().show_editor(ui, &settings, false);
            });
            frame.textures_delta.clear();
            let left = |label: &str| {
                frame
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.x),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing editor label {label}"))
            };
            (left("1"), left("20"))
        };
        let (number, tick) = render(0.0);
        render(-80.0);
        let (new_number, new_tick) = render(0.0);
        assert_eq!(number, new_number);
        assert!((tick - new_tick - 80.0).abs() < 1.0);
    }

    #[test]
    fn folded_editor_navigates_visible_lines_and_preserves_hidden_text() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let source = "select\n  q'[😀]'\nfrom dual;\nselect 2 from dual;";
        app.new_document(source.into(), None);
        app.document_mut().editor.select_bytes(source, 0..0);
        let draw = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut frame = context.run_ui(input, |ui| app.desktop(ui));
            frame.textures_delta.clear();
        };
        app.document().focus_editor(&context);
        app.editor_command(EditorCommand::CollapseFolds, &context);
        draw(&mut app, Vec::new());
        draw(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: Some(egui::Key::ArrowDown),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(app.document().editor.line_column.0, 4);
        assert!(app.document().editor.folds.view().is_some());
        draw(&mut app, vec![egui::Event::Text("-- ".into())]);
        assert_eq!(
            app.document().sheet.text,
            "select\n  q'[😀]'\nfrom dual;\n-- select 2 from dual;"
        );
        app.document_mut().editor.goto = Some(2);
        draw(&mut app, Vec::new());
        assert_eq!(app.document().editor.line_column.0, 2);
        assert!(app.document().editor.folds.view().is_none());
    }

    #[test]
    fn completion_uses_only_the_prefix_and_replaces_the_whole_qualified_column() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let text = "select e.na_old from (select name, city from emp) e";
        let caret = text.find("_old").unwrap();
        app.new_document(text.into(), None);
        app.document_mut().editor.select_bytes(text, caret..caret);
        assert!(app.lookup_column_completions());
        let doc = app.document_mut();
        assert_eq!(doc.editor.caret, caret);
        assert_eq!(doc.editor.completion, ["NAME"]);
        let range = column_completion_range(text, doc.editor.caret);
        replace_range(doc, range, "NAME");
        assert_eq!(
            doc.sheet.text,
            "select e.NAME from (select name, city from emp) e"
        );
    }

    #[test]
    fn projected_completion_replaces_quoted_identifier_and_preserves_case() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let text = "select e.\"Job\" from (select job as \"Job Title\", \"job role\" from emp) e";
        app.new_document(text.into(), None);
        let document = app.document_mut();
        let caret = text.find("Job").unwrap() + 3;
        document.editor.select_bytes(text, caret..caret);
        assert!(app.lookup_column_completions());
        let document = app.document();
        assert_eq!(document.editor.completion, ["\"Job Title\""]);
        let range = column_completion_range(text, caret);
        assert_eq!(&text[range], "\"Job\"");
    }

    #[test]
    fn alt_click_describes_and_alt_drag_selects_columns() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.document_mut().sheet.text = "select\n  id\nfrom employees;".into();
        let widget = app.document().editor.widget_id(app.document().id);
        let render = |app: &mut App, events| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1150.0, 760.0))),
                events,
                ..Default::default()
            };
            context
                .run_ui(raw, |ui| app.desktop(ui))
                .textures_delta
                .clear();
        };
        render(&mut app, Vec::new());
        let editor = context.read_response(widget).unwrap().interact_rect;
        let start = editor.min + vec2(10.0, 7.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::ALT,
        };

        render(
            &mut app,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::ALT),
                egui::Event::PointerMoved(start),
                button(start, true),
            ],
        );
        render(&mut app, vec![button(start, false)]);
        assert_eq!(
            app.output_status,
            "Connect to Oracle to describe an object."
        );
        assert!(app.document().editor.columns.is_none());

        app.output_status.clear();
        let end = start + vec2(28.0, 23.0);
        render(&mut app, vec![button(start, true)]);
        render(&mut app, vec![egui::Event::PointerMoved(end)]);
        render(&mut app, vec![button(end, false)]);
        assert!(app.output_status.is_empty());
        assert!(
            app.document()
                .editor
                .column_selection_text(&app.document().sheet.text)
                .is_some()
        );
    }

    #[test]
    fn unshifted_shortcut_leaves_shifted_key_for_its_own_action() {
        use egui::{Key, Modifiers};
        let mut input = egui::InputState::default();
        input.events.push(egui::Event::Key {
            key: Key::F3,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        });
        assert!(!consume_exact_key(&mut input, Modifiers::NONE, Key::F3));
        assert!(consume_exact_key(&mut input, Modifiers::SHIFT, Key::F3));
        assert!(input.events.is_empty());
    }

    #[test]
    fn trimming_applies_to_the_rectangle_and_keeps_unselected_lines() {
        let mut editor = Editor {
            columns: Some(Selection {
                anchor: Position { line: 1, column: 1 },
                caret: Position { line: 2, column: 9 },
            }),
            ..Editor::default()
        };
        let mut text = "  untouched\r\nx  select  y\r\nx  from    z\r\n  untouched".into();
        assert!(editor.transform_selection(&mut text, EditorCommand::TrimLeading));
        assert_eq!(
            text,
            "  untouched\r\nxselect  y\r\nxfrom    z\r\n  untouched"
        );
        assert!(editor.columns.is_some());
    }

    #[test]
    fn bold_numbers_binds_and_tabs_keep_the_same_caret_column_after_zoom() {
        for scale in [1.0, 1.25, 1.5] {
            let context = Context::default();
            crate::ui::theme::load_fonts(&context);
            crate::ui::theme::apply_style(&context, false);
            let mut input = egui::RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let mut frame = context.run_ui(input, |ui| {
                for size in [12.0, 16.0] {
                    let (font, cell) = editor_font(ui, size);
                    assert!((cell * scale).fract().abs() < 0.001);
                    ui.fonts_mut(|fonts| {
                        let text = "abcde X\n12345 X\n:bind X\nabcde\tX";
                        let galley = fonts.layout_job(highlight(
                            text,
                            font.size,
                            syntax::line_height(size),
                            false,
                        ));
                        for (index, _) in text.match_indices('X') {
                            let caret = galley.pos_from_cursor(CCursor::new(index));
                            assert!(
                                (caret.left() - 6.0 * cell).abs() <= 1.0,
                                "cursor at {index}, size {size}, scale {scale}"
                            );
                        }
                    });
                }
            });
            frame.textures_delta.clear();
        }
    }

    #[test]
    fn rendering_and_rectangular_edits_agree_on_tab_stops() {
        let context = Context::default();
        let mut fonts = FontDefinitions::default();
        install_tab_fonts(&mut fonts);
        context.set_fonts(fonts);

        let text = "a\tZ\n\tZ\nab\tZ";
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            ui.fonts_mut(|fonts| {
                let galley =
                    fonts.layout_job(highlight(text, 14.0, syntax::line_height(14.0), false));
                let cell = fonts.glyph_width(&FontId::monospace(14.0), ' ');
                assert_eq!(galley.text(), text);
                for (character, column) in [(2, 2.0), (5, 2.0), (10, 4.0)] {
                    let caret = galley.pos_from_cursor(CCursor::new(character));
                    assert!((caret.left() - column * cell).abs() <= 1.0);
                }
            });
        });
        output.textures_delta.clear();
        let mut text = text.to_owned();
        let columns = Selection {
            anchor: Position { line: 0, column: 2 },
            caret: Position { line: 1, column: 3 },
        };
        assert_eq!(columns.copy(&text).as_deref(), Some("Z\nZ"));
        assert!(columns.transform_rows(&mut text, |value, _| value.to_lowercase()));
        assert_eq!(text, "a\tz\n\tz\nab\tZ");
    }

    #[test]
    fn selecting_a_position_updates_the_status_before_rendering() {
        let mut editor = Editor::default();
        let byte = "é\r\nβ".len();
        editor.select_bytes("é\r\nβc", byte..byte);
        assert_eq!(editor.line_column, (2, 2));
        assert_eq!(editor.caret, 4);
    }

    #[test]
    fn split_keeps_distinct_cursors_and_one_worksheet_undo_history() {
        let context = Context::default();
        let mut document = super::super::Document {
            id: 1,
            editor: Editor::default(),
            split_editor: None,
            sheet: crate::workspace::Worksheet::new("select 1;".into()),
            results: super::super::Results::default(),
        };
        let first = document.editor.widget_id(document.id);
        let start = CCursorRange::one(CCursor::new(0));
        let mut state = egui::TextEdit::load_state(&context, first).unwrap_or_default();
        state.cursor.set_char_range(Some(start));
        state.store(&context, first);

        document.toggle_split(&context);
        let second = document
            .split_editor
            .as_ref()
            .expect("split pane")
            .widget_id(document.id);
        assert_ne!(first, second);

        let end = CCursorRange::one(CCursor::new(7));
        let mut second_state = egui::TextEdit::load_state(&context, second).expect("split state");
        second_state.cursor.set_char_range(Some(end));
        let mut undo = second_state.undoer();
        undo.add_undo(&(end, "select 1;".into()));
        second_state.set_undoer(undo);
        second_state.store(&context, second);

        let first_state = egui::TextEdit::load_state(&context, first).expect("first pane state");
        assert_eq!(first_state.cursor.char_range(), Some(start));
        assert!(first_state.undoer().has_undo(&(start, "select 2;".into())));
        document.toggle_split(&context);
        assert!(document.split_editor.is_none());
        assert_eq!(document.editor.widget_id(document.id), first);
    }
}
