use std::ops::Range;

use crate::script::{self, TokenKind};

use super::EditorCommand;

pub(super) const TAB_SIZE: usize = 2;

pub(super) fn line_range(text: &str, selection: Range<usize>) -> Range<usize> {
    let start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let end = if !selection.is_empty() && text.as_bytes()[selection.end - 1] == b'\n' {
        selection.end
    } else {
        text[selection.end..]
            .find('\n')
            .map_or(text.len(), |offset| selection.end + offset + 1)
    };
    start..end
}

pub(super) fn line_parts(line: &str) -> (&str, &str) {
    let content = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line);
    (content, &line[content.len()..])
}

pub(super) fn line_ending(text: &str) -> &'static str {
    if text
        .find('\n')
        .is_some_and(|index| index != 0 && text.as_bytes()[index - 1] == b'\r')
    {
        "\r\n"
    } else {
        "\n"
    }
}

pub(super) fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t')
}

pub(super) fn next_tab_stop(column: usize) -> usize {
    column + TAB_SIZE - column % TAB_SIZE
}

pub(super) fn visual_column(text: &str) -> usize {
    visual_column_from(text, 0)
}

pub(super) fn visual_column_from(text: &str, start: usize) -> usize {
    text.chars().fold(start, |column, character| {
        if character == '\t' {
            next_tab_stop(column)
        } else {
            column + 1
        }
    })
}

pub(super) fn expand_tabs(text: &str) -> String {
    expand_tabs_from(text, 0)
}

fn expand_tabs_from(text: &str, start: usize) -> String {
    let mut expanded = String::with_capacity(text.len());
    let mut column = start;
    for character in text.chars() {
        if character == '\t' {
            let end = next_tab_stop(column);
            expanded.extend(std::iter::repeat_n(' ', end - column));
            column = end;
        } else {
            expanded.push(character);
            column += 1;
        }
    }
    expanded
}

fn tabify(line: &str, leading: bool, start: usize) -> String {
    let mut output = String::with_capacity(line.len());
    let mut column = start;
    let mut rest = line;
    while !rest.is_empty() {
        let width = rest.bytes().take_while(|byte| *byte == b' ').count();
        if width > 0 {
            let end = column + width;
            while next_tab_stop(column) <= end {
                let stop = next_tab_stop(column);
                output.push(if stop - column > 1 { '\t' } else { ' ' });
                column = stop;
            }
            output.extend(std::iter::repeat_n(' ', end - column));
            column = end;
            rest = &rest[width..];
            continue;
        }
        let Some(character) = rest.chars().next() else {
            break;
        };
        if leading && character != '\t' {
            output.push_str(rest);
            break;
        }
        output.push(character);
        column = if character == '\t' {
            next_tab_stop(column)
        } else {
            column + 1
        };
        rest = &rest[character.len_utf8()..];
    }
    output
}

pub(super) fn word_range(text: &str, byte: usize) -> Range<usize> {
    let is_word =
        |character: char| character.is_alphanumeric() || matches!(character, '_' | '#' | '$');
    let start = text[..byte]
        .char_indices()
        .rev()
        .take_while(|&(_, character)| is_word(character))
        .last()
        .map_or(byte, |(index, _)| index);
    let end = text[byte..]
        .find(|character| !is_word(character))
        .map_or(text.len(), |offset| byte + offset);
    start..end
}

pub(super) fn transform(text: &str, command: EditorCommand) -> String {
    transform_at_column(text, command, 0)
}

pub(super) fn transform_at_column(text: &str, command: EditorCommand, column: usize) -> String {
    if text.is_empty() && matches!(command, EditorCommand::Indent) {
        return " ".repeat(TAB_SIZE);
    }
    match command {
        EditorCommand::NormalizeKeywords => return normalize_keywords(text),
        EditorCommand::InvertCase => return invert_case(text),
        EditorCommand::Capitalize => return capitalize(text),
        EditorCommand::JoinLines => {
            let mut joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.ends_with('\n') {
                joined.push_str(line_ending(text));
            }
            return joined;
        }
        EditorCommand::SortLines => return sort_lines(text),
        _ => {}
    }

    let mut output = String::with_capacity(text.len());
    let mut previous_blank = false;
    for line in text.split_inclusive('\n') {
        let (line, ending) = line_parts(line);
        let is_blank = line.trim_matches(is_space).is_empty();
        if (is_blank && matches!(command, EditorCommand::RemoveBlankLines))
            || (is_blank
                && previous_blank
                && matches!(command, EditorCommand::RemoveExcessBlankLines))
        {
            continue;
        }
        previous_blank = is_blank;
        match command {
            EditorCommand::Indent => {
                output.extend(std::iter::repeat_n(' ', TAB_SIZE));
                output.push_str(line);
            }
            EditorCommand::Unindent => output.push_str(unindent(line)),
            EditorCommand::TrimLeading => output.push_str(line.trim_start_matches(is_space)),
            EditorCommand::TrimTrailing => output.push_str(line.trim_end_matches(is_space)),
            EditorCommand::TrimExcess => trim_excess(line, &mut output),
            EditorCommand::Untabify => output.push_str(&expand_tabs_from(line, column)),
            EditorCommand::TabifyAll => output.push_str(&tabify(line, false, column)),
            EditorCommand::TabifyLeading => output.push_str(&tabify(line, true, column)),
            _ => output.push_str(line),
        }
        output.push_str(ending);
    }
    output
}

fn unindent(line: &str) -> &str {
    let mut width = 0;
    let mut start = 0;
    for character in line.chars().take_while(|character| is_space(*character)) {
        start += character.len_utf8();
        width = if character == '\t' {
            next_tab_stop(width)
        } else {
            width + 1
        };
        if width >= TAB_SIZE {
            break;
        }
    }
    &line[start..]
}

fn trim_excess(line: &str, output: &mut String) {
    let line = line.trim_end_matches(is_space);
    let content = line.trim_start_matches(is_space);
    output.push_str(&line[..line.len() - content.len()]);
    let mut previous_space = false;
    for character in content.chars() {
        let is_space = is_space(character);
        if !is_space || !previous_space {
            output.push(character);
        }
        previous_space = is_space;
    }
}

fn sort_lines(text: &str) -> String {
    let (mut values, endings): (Vec<_>, Vec<_>) =
        text.split_inclusive('\n').map(line_parts).unzip();
    values.sort_by_cached_key(|line| line.to_lowercase());
    let mut output = String::with_capacity(text.len());
    for (value, ending) in values.into_iter().zip(endings) {
        output.push_str(value);
        output.push_str(ending);
    }
    output
}

fn normalize_keywords(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for token in script::tokens(text) {
        let word = &text[token.bytes];
        if token.kind == TokenKind::Word && script::is_keyword(word) {
            output.push_str(&word.to_ascii_uppercase());
        } else {
            output.push_str(word);
        }
    }
    output
}

fn invert_case(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_uppercase() {
            output.extend(character.to_lowercase());
        } else {
            output.extend(character.to_uppercase());
        }
    }
    output
}

fn capitalize(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut first_in_word = true;
    for character in text.chars() {
        if !character.is_alphanumeric() {
            output.push(character);
            first_in_word = true;
        } else if first_in_word {
            output.extend(character.to_uppercase());
            first_in_word = false;
        } else {
            output.extend(character.to_lowercase());
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_actions_preserve_crlf_and_exclude_the_next_line_at_a_boundary() {
        let text = "  é\r\n x  \r\n";
        let first = line_range(text, 2.."  é\r\n".len());
        assert_eq!(transform(&text[first], EditorCommand::TrimLeading), "é\r\n");
        assert_eq!(
            transform(text, EditorCommand::TrimTrailing),
            "  é\r\n x\r\n"
        );
        assert_eq!(transform("z\r\n\nb", EditorCommand::SortLines), "\r\nb\nz");
        assert_eq!(
            transform("a\r\n  \r\nb", EditorCommand::RemoveBlankLines),
            "a\r\nb"
        );
    }

    #[test]
    fn tab_roundtrip_retains_columns_and_normalize_respects_sql_delimiters() {
        let tabbed = "\té\tfoo";
        let expanded = transform(tabbed, EditorCommand::Untabify);
        assert_eq!(expanded, "  é foo");
        let packed = transform(&expanded, EditorCommand::TabifyAll);
        assert_eq!(expand_tabs(&packed), expanded);
        assert_eq!(
            transform(
                "select 'from', :where -- and\r\nfrom t",
                EditorCommand::NormalizeKeywords
            ),
            "SELECT 'from', :where -- and\r\nFROM t"
        );
        let identifier = "select café_name;";
        assert_eq!(
            &identifier[word_range(identifier, "select café".len())],
            "café_name"
        );
    }
}
