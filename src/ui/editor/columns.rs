use std::ops::{Range, RangeInclusive};

use eframe::egui::Key;

use super::text_ops::{
    expand_tabs, is_space, line_ending, line_parts, next_tab_stop, visual_column,
    visual_column_from,
};
use crate::script;

#[derive(Clone, Copy, Default)]
pub(super) struct Position {
    pub line: usize,
    pub column: usize,
}

impl Position {
    pub fn from_cursor(text: &str, character: usize) -> Self {
        let at = script::char_to_byte(text, character);
        let prefix = &text[..at];
        Self {
            line: prefix.bytes().filter(|&byte| byte == b'\n').count(),
            column: visual_column(
                prefix
                    .rsplit('\n')
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches('\r'),
            ),
        }
    }

    pub fn cursor(self, text: &str) -> usize {
        let mut count = 0;
        for (index, line) in source_lines(text).enumerate() {
            if index == self.line {
                let (line, _) = line_parts(line);
                return count + line[..boundary(line, self.column).before].chars().count();
            }
            count += line.chars().count();
        }
        count
    }
}

#[derive(Clone, Copy)]
pub(super) struct Selection {
    pub anchor: Position,
    pub caret: Position,
}

impl Selection {
    pub fn rows(self) -> RangeInclusive<usize> {
        self.anchor.line.min(self.caret.line)..=self.anchor.line.max(self.caret.line)
    }

    pub fn columns(self) -> Range<usize> {
        self.anchor.column.min(self.caret.column)..self.anchor.column.max(self.caret.column)
    }

    pub fn line_bytes(self, text: &str) -> Range<usize> {
        let rows = self.rows();
        let mut lines = source_lines(text);
        let first = lines
            .by_ref()
            .take(*rows.start())
            .map(str::len)
            .sum::<usize>();
        let length = lines.take(rows.count()).map(str::len).sum::<usize>();
        first..first + length
    }

    pub fn transform_rows(
        self,
        text: &mut String,
        transform: impl Fn(&str, usize) -> String,
    ) -> bool {
        let columns = self.columns();
        if columns.is_empty() {
            return false;
        }
        let range = self.line_bytes(text);
        let mut replacement = String::with_capacity(range.len());
        for row in text[range.clone()].split_inclusive('\n') {
            let (line, ending) = line_parts(row);
            let selected = section_with_tabs(line, columns.clone());
            if selected.is_empty() {
                replacement.push_str(line);
            } else {
                let value = transform(&selected, columns.start);
                if selected == value {
                    replacement.push_str(line);
                } else {
                    write_replacement(line, columns.clone(), &value, &mut replacement);
                }
            }
            replacement.push_str(ending);
        }
        if text[range.clone()] == replacement {
            return false;
        }
        text.replace_range(range, &replacement);
        true
    }

    pub fn move_caret(&mut self, text: &str, key: Key, extend: bool) {
        match key {
            Key::ArrowUp => self.caret.line = self.caret.line.saturating_sub(1),
            Key::ArrowDown => {
                if source_lines(text).nth(self.caret.line + 1).is_some() {
                    self.caret.line += 1;
                }
            }
            Key::ArrowLeft => self.caret.column = self.caret.column.saturating_sub(1),
            Key::ArrowRight => self.caret.column += 1,
            Key::Home => self.caret.column = 0,
            Key::End => {
                self.caret.column = source_lines(text)
                    .nth(self.caret.line)
                    .map_or(0, |line| visual_column(line_parts(line).0));
            }
            _ => return,
        }
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn copy(self, text: &str) -> Option<String> {
        let columns = self.columns();
        if columns.is_empty() {
            return None;
        }
        let mut clipboard = String::new();
        for (index, line) in selected_lines(text, self.rows()).enumerate() {
            if index != 0 {
                clipboard.push('\n');
            }
            let selected = section(line, columns.clone());
            clipboard.push_str(&selected);
            clipboard.extend(std::iter::repeat_n(
                ' ',
                columns.len().saturating_sub(selected.chars().count()),
            ));
        }
        Some(clipboard)
    }

    pub fn delete(&mut self, text: &mut String, backwards: bool) -> bool {
        if self.columns().is_empty() {
            if backwards && self.caret.column == 0 {
                return false;
            }
            self.anchor.column = if backwards {
                self.caret.column - 1
            } else {
                self.caret.column + 1
            };
        }
        self.replace(text, &[], false)
    }

    pub fn paste(&mut self, text: &mut String, value: &str) -> bool {
        let mut rows = value
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .collect::<Vec<_>>();
        if rows.len() > 1 && rows.last() == Some(&"") {
            rows.pop();
        }
        self.replace(text, &rows, false)
    }

    /// Applies the rectangle in one buffer edit. A single supplied row is repeated over the selection.
    pub fn replace(&mut self, text: &mut String, values: &[&str], retain_selection: bool) -> bool {
        let rows = self.rows();
        let columns = self.columns();
        let first = *rows.start();
        let last = (*rows.end()).max(first + values.len().saturating_sub(1));
        let mut replacement = String::new();
        let mut width = 0;
        let default_ending = line_ending(text);
        let range = {
            let mut source = source_lines(text);
            let start = source.by_ref().take(first).map(str::len).sum::<usize>();
            let mut end = start;
            for index in first..=last {
                let line = source.next().unwrap_or_default();
                end += line.len();
                let (line, ending) = line_parts(line);
                let value = match values {
                    [value] => *value,
                    rows => rows.get(index - first).copied().unwrap_or_default(),
                };
                let column_range = if index <= *rows.end() {
                    columns.clone()
                } else {
                    columns.start..columns.start
                };
                write_replacement(line, column_range, value, &mut replacement);
                if ending.is_empty() && index < last {
                    replacement.push_str(default_ending);
                } else {
                    replacement.push_str(ending);
                }
                width = width.max(visual_column_from(value, columns.start) - columns.start);
            }
            start..end
        };
        if self.anchor.line > self.caret.line {
            self.anchor.line = last;
        } else {
            self.caret.line = last;
        }
        self.anchor.column = columns.start;
        self.caret.column = columns.start + width;
        if !retain_selection {
            self.anchor.column = self.caret.column;
        }
        if text[range.clone()] == replacement {
            return false;
        }
        text.replace_range(range, &replacement);
        true
    }

    pub fn align(&mut self, text: &mut String, align: Align) -> bool {
        let columns = self.columns();
        let width = columns.len();
        if width == 0 {
            return false;
        }
        let values = selected_lines(text, self.rows())
            .map(|line| {
                let selected = section(line, columns.clone());
                let trimmed = selected.trim_matches(is_space);
                let padding = width - trimmed.chars().count();
                let left = match align {
                    Align::Left => 0,
                    Align::Center => padding / 2,
                    Align::Right => padding,
                };
                format!(
                    "{}{trimmed}{}",
                    " ".repeat(left),
                    " ".repeat(padding - left)
                )
            })
            .collect::<Vec<_>>();
        self.replace(
            text,
            &values.iter().map(String::as_str).collect::<Vec<_>>(),
            true,
        )
    }

    pub fn number(&mut self, text: &mut String, options: &NumberOptions) -> Result<bool, ()> {
        let columns = self.columns();
        let mut offset = 0_i64;
        let mut values = Vec::new();
        for line in selected_lines(text, self.rows()) {
            if options.skip_blank && line.trim_matches(is_space).is_empty() {
                values.push(if columns.is_empty() {
                    String::new()
                } else {
                    section(line, columns.clone())
                });
                continue;
            }
            let number = options
                .increment
                .checked_mul(offset)
                .and_then(|offset| options.first.checked_add(offset))
                .ok_or(())?;
            let number = if options.hex {
                let sign = if number < 0 { "-" } else { "" };
                format!("{sign}{:x}", number.unsigned_abs())
            } else {
                number.to_string()
            };
            offset += 1;
            values.push(number);
        }
        let width = values.iter().map(String::len).max().unwrap_or(0);
        for value in &mut values {
            if value.is_empty() {
                continue;
            }
            let padding = width - value.len();
            if options.zeros {
                value.insert_str(usize::from(value.starts_with('-')), &"0".repeat(padding));
            } else {
                value.insert_str(0, &" ".repeat(padding));
            }
        }
        Ok(self.replace(
            text,
            &values.iter().map(String::as_str).collect::<Vec<_>>(),
            !columns.is_empty(),
        ))
    }
}

pub(super) enum Align {
    Left,
    Center,
    Right,
}

pub(super) struct NumberOptions {
    pub first: i64,
    pub increment: i64,
    pub hex: bool,
    pub zeros: bool,
    pub skip_blank: bool,
}

impl Default for NumberOptions {
    fn default() -> Self {
        Self {
            first: 1,
            increment: 1,
            hex: false,
            zeros: false,
            skip_blank: false,
        }
    }
}

struct Boundary {
    before: usize,
    after: usize,
    left_spaces: usize,
    right_spaces: usize,
}

fn boundary(line: &str, target: usize) -> Boundary {
    let mut column = 0;
    for (index, character) in line.char_indices() {
        if column == target {
            return Boundary {
                before: index,
                after: index,
                left_spaces: 0,
                right_spaces: 0,
            };
        }
        let end = if character == '\t' {
            next_tab_stop(column)
        } else {
            column + 1
        };
        if target < end {
            return Boundary {
                before: index,
                after: index + character.len_utf8(),
                left_spaces: target - column,
                right_spaces: end - target,
            };
        }
        column = end;
    }
    Boundary {
        before: line.len(),
        after: line.len(),
        left_spaces: target.saturating_sub(column),
        right_spaces: 0,
    }
}

fn write_replacement(line: &str, columns: Range<usize>, value: &str, output: &mut String) {
    let left = boundary(line, columns.start);
    if value.is_empty() && (columns.is_empty() || left.before == line.len()) {
        output.push_str(line);
        return;
    }
    let right = boundary(line, columns.end);
    output.push_str(&line[..left.before]);
    output.extend(std::iter::repeat_n(' ', left.left_spaces));
    output.push_str(value);
    output.extend(std::iter::repeat_n(' ', right.right_spaces));
    output.push_str(&line[right.after..]);
}

fn section(line: &str, columns: Range<usize>) -> String {
    let expanded = expand_tabs(line);
    let start = script::char_to_byte(&expanded, columns.start);
    let end = script::char_to_byte(&expanded, columns.end);
    expanded[start..end].to_owned()
}

fn section_with_tabs(line: &str, columns: Range<usize>) -> String {
    let left = boundary(line, columns.start);
    if left.before == line.len() {
        return String::new();
    }
    let right = boundary(line, columns.end);
    if left.after > right.before {
        return " ".repeat(columns.len());
    }
    let mut selected = " ".repeat(left.right_spaces);
    selected.push_str(&line[left.after..right.before]);
    if right.before != right.after {
        selected.extend(std::iter::repeat_n(' ', right.left_spaces));
    }
    selected
}

fn source_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('\n')
        .chain((text.is_empty() || text.ends_with('\n')).then_some(""))
}

fn selected_lines(text: &str, rows: RangeInclusive<usize>) -> impl Iterator<Item = &str> {
    source_lines(text)
        .skip(*rows.start())
        .take(rows.end() - rows.start() + 1)
        .map(|line| line_parts(line).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(first: (usize, usize), last: (usize, usize)) -> Selection {
        Selection {
            anchor: Position {
                line: first.0,
                column: first.1,
            },
            caret: Position {
                line: last.0,
                column: last.1,
            },
        }
    }

    #[test]
    fn rectangular_cut_and_paste_keep_unicode_and_crlf() {
        let mut text = String::from("éABC\r\n\t界!\r\nQ\r\n");
        let mut block = selection((2, 3), (0, 1));
        assert_eq!(block.copy(&text).as_deref(), Some("AB\n 界\n  "));
        assert!(block.delete(&mut text, false));
        assert_eq!(text, "éC\r\n !\r\nQ\r\n");
        assert!(block.paste(&mut text, "1\n22\n333"));
        assert_eq!(text, "é1C\r\n 22!\r\nQ333\r\n");
    }

    #[test]
    fn block_paste_can_extend_a_short_file_and_alignment_keeps_the_suffix() {
        let mut text = String::from("a  ;\r\nbc ;");
        let mut block = selection((0, 0), (1, 3));
        assert!(block.align(&mut text, Align::Right));
        assert_eq!(text, "  a;\r\n bc;");
        let mut block = selection((1, 5), (1, 5));
        assert!(block.paste(&mut text, "x\ny\n"));
        assert_eq!(text, "  a;\r\n bc; x\r\n     y");
    }
}
