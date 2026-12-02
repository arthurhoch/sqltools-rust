use std::{collections::VecDeque, ops::Range, sync::Arc};

use eframe::egui::{self, Context, Id};

use super::{App, CCursor, CCursorRange, Document, Selection, script};

const CLIPBOARD_ITEMS: usize = 20;
const CLIPBOARD_ITEM_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub(in crate::ui) struct ClipboardRing {
    items: VecDeque<Arc<str>>,
    previous_paste: Option<Paste>,
}

struct Paste {
    widget: Id,
    before: CCursorRange,
    after: CCursorRange,
    columns: Option<Selection>,
}

impl ClipboardRing {
    pub(in crate::ui) fn end_paste(&mut self) {
        self.previous_paste = None;
    }

    pub(in crate::ui) fn observe_input(&mut self, context: &Context) {
        if self.previous_paste.is_some()
            && context.input(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Text(_)
                            | egui::Event::Ime(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Cut
                            | egui::Event::Copy
                            | egui::Event::Key { pressed: true, .. }
                            | egui::Event::PointerButton { pressed: true, .. }
                    )
                })
            })
        {
            self.end_paste();
        }
    }

    pub(super) fn record_copies(&mut self, context: &Context, first_output: usize) {
        context.output(|output| {
            for command in output.commands.get(first_output..).unwrap_or_default() {
                if let egui::OutputCommand::CopyText(text) = command {
                    self.record(text);
                }
            }
        });
    }

    fn record(&mut self, text: &str) {
        if text.is_empty() || text.len() > CLIPBOARD_ITEM_BYTES {
            return;
        }
        self.end_paste();
        self.items.retain(|item| &**item != text);
        self.items.push_front(Arc::from(text));
        self.items.truncate(CLIPBOARD_ITEMS);
    }

    fn paste(&mut self, context: &Context, document: &mut Document) -> bool {
        if self.items.is_empty() {
            return false;
        }
        let widget = document.editor.widget_id(document.id);
        let mut state = egui::TextEdit::load_state(context, widget).unwrap_or_default();
        let mut undo = state.undoer();
        let mut before = worksheet_cursor(document);
        let mut columns = document.editor.columns;
        if let Some(previous) = self.previous_paste.take()
            && previous.widget == widget
            && previous.after == before
        {
            let current = (before, document.sheet.text.clone());
            if let Some((cursor, text)) = undo.undo(&current)
                && *cursor == previous.before
            {
                before = *cursor;
                document.sheet.text.clone_from(text);
                columns = previous.columns;
                self.items.rotate_left(1);
            } else {
                undo = state.undoer();
            }
        }
        undo.add_undo(&(before, document.sheet.text.clone()));
        let value = &self.items[0];
        if let Some(mut target) = columns {
            target.paste(&mut document.sheet.text, value);
            document.editor.columns = Some(target);
            document.editor.sync_column_cursor(&document.sheet.text);
        } else {
            let sorted = before.sorted_cursors();
            let text = &mut document.sheet.text;
            let range = script::char_to_byte(text, sorted[0].index.into())
                ..script::char_to_byte(text, sorted[1].index.into());
            let end = range.start + value.len();
            text.replace_range(range, value);
            document.editor.select_bytes(text, end..end);
        }
        let after = worksheet_cursor(document);
        let new_state = (after, document.sheet.text.clone());
        undo.feed_state(context.input(|input| input.time), &new_state);
        undo.add_undo(&new_state);
        state.set_undoer(undo);
        state.cursor.set_char_range(Some(after));
        state.store(context, widget);
        self.previous_paste = Some(Paste {
            widget,
            before,
            after,
            columns,
        });
        document.sheet.modified = true;
        document.editor.completion.clear();
        document.focus_editor(context);
        true
    }
}

impl App {
    pub(in crate::ui) fn paste_from_ring(&mut self, context: &Context) {
        if self
            .clipboard
            .paste(context, &mut self.documents[self.active])
        {
            self.dirty_snapshot = true;
        } else {
            self.notice("Copy text from a worksheet to add it to the clipboard ring.");
        }
    }

    pub(in crate::ui) fn bookmarked_lines(&mut self, context: &Context, copy: bool, remove: bool) {
        let document = &mut self.documents[self.active];
        let ranges = bookmarked_ranges(&document.sheet.text, &document.sheet.bookmarks);
        if ranges.is_empty() {
            return;
        }
        if copy {
            let mut content = String::new();
            for range in &ranges {
                content.push_str(&document.sheet.text[range.clone()]);
            }
            self.clipboard.record(&content);
            context.copy_text(content);
        }
        if remove {
            let widget = document.editor.widget_id(document.id);
            let mut state = egui::TextEdit::load_state(context, widget).unwrap_or_default();
            let mut undo = state.undoer();
            undo.add_undo(&(worksheet_cursor(document), document.sheet.text.clone()));
            let first = ranges[0].start;
            for range in ranges.into_iter().rev() {
                document.sheet.text.replace_range(range, "");
            }
            for slot in &mut document.sheet.numbered_bookmarks {
                if let Some(line) = *slot {
                    let before = document
                        .sheet
                        .bookmarks
                        .partition_point(|&mark| mark < line);
                    *slot = (document.sheet.bookmarks.get(before) != Some(&line))
                        .then_some(line.saturating_sub(before));
                }
            }
            document.sheet.bookmarks.clear();
            document
                .editor
                .select_bytes(&document.sheet.text, first..first);
            let new_state = (worksheet_cursor(document), document.sheet.text.clone());
            undo.feed_state(context.input(|input| input.time), &new_state);
            undo.add_undo(&new_state);
            state.set_undoer(undo);
            state.store(context, widget);
            document.sheet.modified = true;
            self.dirty_snapshot = true;
            document.focus_editor(context);
        }
    }
}

fn worksheet_cursor(document: &Document) -> CCursorRange {
    let editor = &document.editor;
    let other = if editor.caret == editor.selection.start {
        editor.selection.end
    } else {
        editor.selection.start
    };
    CCursorRange::two(CCursor::new(editor.caret), CCursor::new(other))
}

fn bookmarked_ranges(text: &str, bookmarks: &[usize]) -> Vec<Range<usize>> {
    let mut start = 0;
    text.split_inclusive('\n')
        .enumerate()
        .filter_map(|(index, line)| {
            let end = start + line.len();
            let range = start..end;
            start = end;
            bookmarks.contains(&(index + 1)).then_some(range)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_replaces_last_paste_and_undo_restores_original_selection() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.new_document("select α from dual".into(), None);
        app.clipboard.record("旧");
        app.clipboard.record("最新");
        let document = app.document_mut();
        document.editor.select_bytes(&document.sheet.text, 7..9);

        let mut frame = context.run_ui(egui::RawInput::default(), |ui| {
            app.paste_from_ring(ui.ctx());
            assert_eq!(app.document().sheet.text, "select 最新 from dual");
            app.paste_from_ring(ui.ctx());
            assert_eq!(app.document().sheet.text, "select 旧 from dual");
            let document = app.document();
            let widget = document.editor.widget_id(document.id);
            let mut undo = egui::TextEdit::load_state(ui.ctx(), widget)
                .unwrap()
                .undoer();
            let (_, before) = undo
                .undo(&(worksheet_cursor(document), document.sheet.text.clone()))
                .unwrap();
            assert_eq!(before, "select α from dual");
        });
        frame.textures_delta.clear();
    }

    #[test]
    fn intervening_action_inserts_in_new_location_and_bookmark_copy_keeps_line_endings() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.new_document("one\r\nkeep\r\nthree".into(), None);
        app.document_mut().sheet.bookmarks = vec![1, 3];
        let mut frame = context.run_ui(egui::RawInput::default(), |ui| {
            app.bookmarked_lines(ui.ctx(), true, true);
            assert_eq!(app.document().sheet.text, "keep\r\n");
            assert!(app.document().sheet.bookmarks.is_empty());
            assert_eq!(&*app.clipboard.items[0], "one\r\nthree");
            app.paste_from_ring(ui.ctx());
            app.clipboard.end_paste();
            app.paste_from_ring(ui.ctx());
            assert_eq!(
                app.document().sheet.text,
                "one\r\nthreeone\r\nthreekeep\r\n"
            );
        });
        frame.textures_delta.clear();
    }
}
