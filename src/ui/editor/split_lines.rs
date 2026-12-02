use std::ops::Range;

use eframe::egui::{self, Context};

use crate::workspace::SplitLineOptions;

use super::{App, line_ending, replace_range, status_position, stream_selection, text_ops};

pub(in crate::ui) struct SplitLines {
    document: u64,
    selection: Range<usize>,
    options: SplitLineOptions,
    error: Option<&'static str>,
}

impl App {
    pub(in crate::ui) fn open_split_lines(&mut self) {
        let document = self.document();
        let selection = stream_selection(&document.sheet.text, &document.editor.selection);
        if selection.is_empty() {
            self.notice("Select text in stream mode to split it across lines.");
            return;
        }
        self.split_lines = Some(SplitLines {
            document: document.id,
            selection,
            options: self.preferences.settings.split_lines.clone(),
            error: None,
        });
    }

    pub(in crate::ui) fn show_split_lines(&mut self, context: &Context) {
        let Some(dialog) = &mut self.split_lines else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("split-lines")).show(context, |ui| {
            use egui::DragValue;

            ui.heading("Split Lines");
            egui::Grid::new("split-line-margins").show(ui, |ui| {
                ui.label("Left margin");
                ui.add(DragValue::new(&mut dialog.options.left).range(1..=500));
                ui.end_row();
                ui.label("Right margin");
                ui.add(DragValue::new(&mut dialog.options.right).range(1..=500));
                ui.end_row();
            });
            ui.checkbox(&mut dialog.options.advanced, "Advanced options");
            ui.add_enabled_ui(dialog.options.advanced, |ui| {
                egui::Grid::new("split-line-delimiters").show(ui, |ui| {
                    for (label, text) in [
                        ("Insert new line after", &mut dialog.options.break_after),
                        ("Ignore breaks between", &mut dialog.options.ignore_between),
                        (
                            "Preserve text between",
                            &mut dialog.options.preserve_between,
                        ),
                    ] {
                        ui.label(label);
                        ui.text_edit_singleline(text);
                        ui.end_row();
                    }
                });
            });
            if let Some(error) = dialog.error {
                ui.label(error);
            }
            ui.horizontal(|ui| {
                apply = ui.button("OK").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if cancel || modal.should_close() {
            self.split_lines = None;
            return;
        }
        if !apply {
            return;
        }
        let Some(doc) = self
            .documents
            .iter_mut()
            .find(|doc| doc.id == dialog.document)
        else {
            self.split_lines = None;
            return;
        };
        let Some(source) = doc.sheet.text.get(dialog.selection.clone()) else {
            self.split_lines = None;
            return;
        };
        let column = status_position(&doc.sheet.text[..dialog.selection.start]).1 - 1;
        match wrap(
            source,
            column,
            line_ending(&doc.sheet.text),
            &dialog.options,
        ) {
            Ok(formatted) => {
                if formatted != source {
                    replace_range(doc, dialog.selection.clone(), &formatted);
                    self.dirty_snapshot = true;
                }
                self.preferences.settings.split_lines = dialog.options.clone();
                self.split_lines = None;
                self.persist_preferences();
            }
            Err(error) => dialog.error = Some(error),
        }
    }
}

fn wrap(
    source: &str,
    first_column: usize,
    ending: &str,
    options: &SplitLineOptions,
) -> Result<String, &'static str> {
    if options.left == 0 || options.right < options.left {
        return Err("The right margin must come at or after the left margin.");
    }
    let preserve = pairs(options.advanced, &options.preserve_between)?;
    let ignore = pairs(options.advanced, &options.ignore_between)?;
    let break_after = if options.advanced {
        options.break_after.as_str()
    } else {
        ""
    };
    let indent = " ".repeat(options.left - 1);
    let mut output = String::with_capacity(source.len());
    let mut inside: Option<char> = None;
    let mut ignores = Vec::new();
    let mut column = first_column;
    let mut first = true;
    let mut forced_break = false;
    let mut characters = source.char_indices().peekable();
    while let Some(&(start, _)) = characters.peek() {
        let mut newlines = 0;
        while let Some((_, character)) =
            characters.next_if(|&(_, character)| character.is_whitespace())
        {
            newlines += usize::from(character == '\n');
        }
        let Some(&(word_start, _)) = characters.peek() else {
            if newlines > 0 {
                output.push_str(&ending.repeat(newlines));
            }
            break;
        };
        if newlines > 1 || (first && newlines == 1) {
            output.push_str(&ending.repeat(newlines));
            column = 0;
        } else if forced_break {
            output.push_str(ending);
            column = 0;
        }
        let mut end = word_start;
        forced_break = false;
        while let Some(&(index, character)) = characters.peek() {
            if inside.is_none() && character.is_whitespace() {
                break;
            }
            characters.next();
            end = index + character.len_utf8();
            if let Some(close) = inside {
                if character == close {
                    if matches!(close, '\'' | '"')
                        && characters.next_if(|&(_, next)| next == close).is_some()
                    {
                        end += close.len_utf8();
                    } else {
                        inside = None;
                    }
                }
                continue;
            }
            if let Some(close) = closing(&preserve, character) {
                inside = Some(close);
            } else if ignores.last().is_some_and(|&close| close == character) {
                ignores.pop();
            } else if let Some(close) = closing(&ignore, character) {
                ignores.push(close);
            } else if ignores.is_empty() && break_after.contains(character) {
                forced_break = true;
                break;
            }
        }
        if inside.is_some() {
            return Err("The selected text has an incomplete protected pair.");
        }
        let word = &source[word_start..end];
        let space = usize::from(!first && column > options.left - 1 && word_start != start);
        let word_width = text_ops::visual_column(word);
        if column.saturating_add(space).saturating_add(word_width) > options.right
            && column > options.left - 1
        {
            output.push_str(ending);
            column = 0;
        }
        if column == 0 {
            output.push_str(&indent);
            column = options.left - 1;
        } else if space > 0 && column > options.left - 1 {
            output.push(' ');
            column += 1;
        }
        output.push_str(word);
        column = word
            .rsplit_once('\n')
            .map_or(column + word_width, |(_, tail)| {
                text_ops::visual_column(tail)
            });
        first = false;
    }
    Ok(output)
}

fn pairs(enabled: bool, source: &str) -> Result<Vec<(char, char)>, &'static str> {
    if !enabled {
        return Ok(Vec::new());
    }
    let mut characters = source.trim().chars();
    let mut pairs = Vec::new();
    while let Some(open) = characters.next() {
        let close = characters
            .next()
            .ok_or("Enter delimiters as complete pairs of characters.")?;
        pairs.push((open, close));
    }
    Ok(pairs)
}

fn closing(pairs: &[(char, char)], character: char) -> Option<char> {
    pairs
        .iter()
        .find(|(open, _)| *open == character)
        .map(|(_, close)| *close)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_quoted_text_parenthetical_commas_and_blank_lines() {
        let options = SplitLineOptions {
            advanced: true,
            left: 3,
            ..Default::default()
        };
        let original = "é, f(1, 2), 'a   b', 'it''s ok'\r\n\r\nnext";
        assert_eq!(
            wrap(original, 0, "\r\n", &options),
            Ok("  é,\r\n  f(1, 2),\r\n  'a   b',\r\n  'it''s ok'\r\n\r\n  next".into()),
        );
        assert!(wrap("x, 'incomplete", 0, "\n", &options).is_err());
    }
}
