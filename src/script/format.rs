mod brick;
mod case;
mod declaration;
mod delete;
mod expression;
mod insert;
mod plsql;
mod predicate;
mod projection;
mod sql;
mod update;

use std::ops::Range;

use super::{Command, TokenKind, is_create_modifier, statements, tokens};

const TAB_WIDTH: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FormatOptions {
    pub indent_width: u8,
    pub line_width: u16,
    pub items_per_row: u8,
    pub brick_lists: bool,
    pub compact_selects: bool,
    pub linked_merge_lists: bool,
    pub keep_first_projection_inline: bool,
    pub lowercase_aliases: bool,
    pub plsql: PlsqlOptions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PlsqlOptions {
    pub separate_declarations: bool,
    pub separate_subprograms: bool,
    pub separate_control_flow: bool,
    pub separate_dml: bool,
    pub blank_before_comments: bool,
    pub blank_after_unit_header: bool,
}

impl Default for PlsqlOptions {
    fn default() -> Self {
        Self {
            separate_declarations: true,
            separate_subprograms: true,
            separate_control_flow: true,
            separate_dml: true,
            blank_before_comments: true,
            blank_after_unit_header: true,
        }
    }
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            indent_width: 2,
            line_width: 80,
            items_per_row: 3,
            brick_lists: false,
            compact_selects: false,
            linked_merge_lists: true,
            keep_first_projection_inline: false,
            lowercase_aliases: false,
            plsql: PlsqlOptions::default(),
        }
    }
}

#[cfg(test)]
fn format_sql(source: &str) -> String {
    format_sql_with_options(source, FormatOptions::default())
}

pub fn format_sql_with_options(source: &str, options: FormatOptions) -> String {
    format_statements(source, source, 0, options)
}

#[cfg(test)]
fn format_sql_selection(source: &str, range: Range<usize>) -> String {
    format_sql_selection_with_options(source, range, FormatOptions::default())
}

/// Formats the selected byte range and returns the replacement text for that range.
pub fn format_sql_selection_with_options(
    source: &str,
    range: Range<usize>,
    options: FormatOptions,
) -> String {
    let Some(selection) = source.get(range.clone()) else {
        return String::new();
    };
    let cuts_token = tokens(source)
        .take_while(|token| token.bytes.start < range.end)
        .filter(|token| token.kind != TokenKind::Whitespace)
        .any(|token| {
            token.bytes.start < range.start && range.start < token.bytes.end
                || token.bytes.start < range.end && range.end < token.bytes.end
        });
    if cuts_token || splits_operator(source, range.start) || splits_operator(source, range.end) {
        return selection.to_owned();
    }

    let inner = selection.trim();
    let start = selection.len() - selection.trim_start().len();
    if !inner.is_empty() {
        let lexemes = lex(inner);
        if range.start == 0
            && range.end == source.len()
            && plsql::is_unit(&lexemes)
            && super::outline_is_complete(source)
        {
            return format_sql_with_options(source, options);
        }
        let offset = range.start + start;
        let end = offset + inner.len();
        let in_unit = statements(source)
            .take_while(|statement| statement.bytes.start <= offset)
            .any(|statement| {
                statement.command == Command::Sql
                    && statement.bytes.end >= end
                    && (statement.bytes.start < offset || statement.bytes.end > end)
                    && super::significant_tokens(statement.text(source))
                        .next()
                        .is_some_and(|first| {
                            let text = statement.text(source);
                            matches!(
                                super::terminator(first, &text[first.len()..]),
                                super::Terminator::PlSql
                            )
                        })
            });
        if in_unit || plsql::is_fragment(&lexemes) {
            if let Some(formatted) = plsql::format_fragment(
                &lexemes,
                line_ending(source),
                indentation(source, offset),
                options,
            )
            .filter(|formatted| same_tokens(&lexemes, formatted, options))
            {
                return format!(
                    "{}{formatted}{}",
                    &selection[..start],
                    &source[end..range.end]
                );
            }
            if in_unit {
                return selection.to_owned();
            }
        }
    }
    format_statements(selection, source, range.start, options)
}

fn splits_operator(source: &str, offset: usize) -> bool {
    offset
        .checked_sub(1)
        .and_then(|start| source.get(start..=offset))
        .is_some_and(compound_symbol)
}

fn compound_symbol(symbol: &str) -> bool {
    matches!(
        symbol,
        ":=" | "=>"
            | "||"
            | "<="
            | ">="
            | "<>"
            | "!="
            | "~="
            | "^="
            | ".."
            | "**"
            | "<<"
            | ">>"
            | "@@"
    )
}

fn format_statements(
    text: &str,
    source: &str,
    source_offset: usize,
    options: FormatOptions,
) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    let whole_document = source_offset == 0 && source.len() == text.len();
    let eol = line_ending(source);
    let mut previous_start = source_offset;
    let mut line_start = source[..source_offset]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    for statement in statements(text).filter(|statement| statement.command == Command::Sql) {
        let mut bytes = statement.bytes.clone();
        let mut lexemes = lex(statement.text(text));
        let tail = &text[bytes.end..];
        if lexemes
            .first()
            .is_some_and(|token| token.any_word(&["DELETE", "MERGE", "INSERT", "SELECT", "WITH"]))
            && tail.trim_start().starts_with(';')
        {
            bytes.end += tail.len() - tail.trim_start().len() + 1;
            lexemes = lex(&text[bytes.clone()]);
        }
        let start = source_offset + statement.bytes.start;
        if let Some(index) = source[previous_start..start].rfind('\n') {
            line_start = previous_start + index + 1;
        }
        previous_start = start;
        let prefix = &source[line_start..start];
        let leading = prefix.bytes().all(|byte| matches!(byte, b' ' | b'\t'));
        let normalize_start = whole_document && leading;
        let base = if normalize_start {
            0
        } else {
            leading_columns(prefix)
        };
        let formatted = if plsql::is_unit(&lexemes) {
            plsql::format(&lexemes, eol, base, options, false)
        } else {
            sql::format(&lexemes, eol, base, options)
        };
        if let Some(formatted) = formatted.filter(|result| same_tokens(&lexemes, result, options)) {
            let replacement_start = if normalize_start {
                line_start.max(copied)
            } else {
                bytes.start
            };
            output.push_str(&text[copied..replacement_start]);
            output.push_str(&formatted);
            copied = bytes.end;
        }
    }
    output.push_str(&text[copied..]);
    output
}

fn same_tokens(original: &[Lexeme<'_>], formatted: &str, options: FormatOptions) -> bool {
    let formatted = lex(formatted);
    original.len() == formatted.len()
        && original.iter().zip(formatted).all(|(original, formatted)| {
            original.kind == formatted.kind
                && (original.text == formatted.text
                    || original.kind == TokenKind::Comment
                        && same_block_comment(original.text, formatted.text)
                    || options.lowercase_aliases
                        && original.kind == TokenKind::Word
                        && original.text.eq_ignore_ascii_case(formatted.text))
        })
}

fn same_block_comment(left: &str, right: &str) -> bool {
    if !left.starts_with("/*") || !right.starts_with("/*") || left.starts_with("/*+") {
        return false;
    }
    let Some((left_first, left_rest)) = left.split_once('\n') else {
        return false;
    };
    let Some((right_first, right_rest)) = right.split_once('\n') else {
        return false;
    };
    left_first == right_first
        && left_rest
            .split_inclusive('\n')
            .map(|line| line.trim_start_matches([' ', '\t']))
            .eq(right_rest
                .split_inclusive('\n')
                .map(|line| line.trim_start_matches([' ', '\t'])))
}

fn line_ending(source: &str) -> &'static str {
    match source.as_bytes().iter().position(|&byte| byte == b'\n') {
        Some(index) if index > 0 && source.as_bytes()[index - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}

fn indentation(source: &str, at: usize) -> usize {
    leading_columns(source[..at].rsplit('\n').next().unwrap_or_default())
}

fn leading_columns(line: &str) -> usize {
    line.bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .fold(0, |column, byte| {
            if byte == b'\t' {
                column + TAB_WIDTH - column % TAB_WIDTH
            } else {
                column + 1
            }
        })
}

#[derive(Clone, Copy)]
struct Lexeme<'a> {
    text: &'a str,
    leading: &'a str,
    kind: TokenKind,
}

impl Lexeme<'_> {
    fn word(self, name: &str) -> bool {
        self.kind == TokenKind::Word && self.text.eq_ignore_ascii_case(name)
    }

    fn any_word(self, names: &[&str]) -> bool {
        self.kind == TokenKind::Word
            && names
                .iter()
                .any(|name| self.text.eq_ignore_ascii_case(name))
    }

    fn comment(self) -> bool {
        self.kind == TokenKind::Comment
    }
}

fn lex(source: &str) -> Vec<Lexeme<'_>> {
    let mut result: Vec<Lexeme<'_>> = Vec::new();
    let mut last_end = 0;
    let mut last_start = 0;
    for token in tokens(source).filter(|token| token.kind != TokenKind::Whitespace) {
        let start = token.bytes.start;
        let mut end = token.bytes.end;
        let text = &source[start..end];
        if token.kind == TokenKind::Comment
            && text.starts_with("--")
            && text.ends_with('\r')
            && source.as_bytes().get(end) == Some(&b'\n')
        {
            end -= 1;
        }
        if start == last_end
            && token.kind == TokenKind::Symbol
            && let Some(previous) = result
                .last_mut()
                .filter(|item| item.kind == TokenKind::Symbol)
            && compound_symbol(&source[last_start..end])
        {
            previous.text = &source[last_start..end];
        } else {
            result.push(Lexeme {
                text: &source[start..end],
                leading: &source[last_end..start],
                kind: token.kind,
            });
            last_start = start;
        }
        last_end = end;
    }
    result
}

#[derive(Clone, Copy)]
enum Gap {
    Inline,
    Flat,
    KeepLine,
    Line,
    OneLine,
    BlankLine,
    LineAt(usize),
    Pad(usize),
}

struct Writer<'a> {
    output: String,
    previous: Option<Lexeme<'a>>,
    eol: &'static str,
    base: usize,
    options: FormatOptions,
}

impl<'a> Writer<'a> {
    fn new(eol: &'static str, base: usize, options: FormatOptions) -> Self {
        Self {
            output: String::new(),
            previous: None,
            eol,
            base,
            options,
        }
    }

    fn push(&mut self, token: Lexeme<'a>, level: usize, gap: Gap) {
        self.push_spelling(token, level, gap, token.text);
    }

    fn push_spelling(&mut self, token: Lexeme<'a>, level: usize, gap: Gap, spelling: &str) {
        if let Some(previous) = self.previous {
            let line_count = token.leading.bytes().filter(|&byte| byte == b'\n').count();
            if matches!(
                gap,
                Gap::Line | Gap::OneLine | Gap::BlankLine | Gap::LineAt(_)
            ) || previous.text.starts_with("--")
                || line_count > 1 && !matches!(gap, Gap::Flat)
                || line_count != 0 && matches!(gap, Gap::KeepLine)
            {
                if matches!(gap, Gap::BlankLine) {
                    self.output.push_str(self.eol);
                    self.output.push_str(self.eol);
                } else if line_count == 0 {
                    self.output.push_str(self.eol);
                } else {
                    for (index, byte) in token.leading.bytes().enumerate() {
                        if byte == b'\n' {
                            if matches!(
                                index
                                    .checked_sub(1)
                                    .and_then(|index| token.leading.as_bytes().get(index)),
                                Some(b'\r')
                            ) {
                                self.output.push('\r');
                            }
                            self.output.push('\n');
                            if matches!(gap, Gap::OneLine) {
                                break;
                            }
                        }
                    }
                }
                let indents = match gap {
                    Gap::LineAt(column) => column,
                    _ => level * usize::from(self.options.indent_width.clamp(1, 32)),
                };
                self.output
                    .extend(std::iter::repeat_n(' ', self.base + indents));
            } else if let Gap::Pad(space) = gap {
                self.output.extend(std::iter::repeat_n(' ', space));
            } else if space_between(previous, token) {
                self.output.push(' ');
            }
        }
        self.output.push_str(spelling);
        self.previous = Some(token);
    }

    fn verbatim(&mut self, tokens: &[Lexeme<'a>], level: usize, gap: Gap) {
        if let Some((&first, rest)) = tokens.split_first() {
            self.push(first, level, gap);
            for &token in rest {
                self.output.push_str(token.leading);
                self.output.push_str(token.text);
                self.previous = Some(token);
            }
        }
    }

    fn column(&self) -> usize {
        self.output
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
    }

    fn visual_column(&self) -> usize {
        self.output.rsplit_once('\n').map_or_else(
            || self.base + self.output.chars().count(),
            |(_, line)| line.chars().count(),
        )
    }

    fn concat_needs_line(&self, operator: Lexeme<'_>, operand: Lexeme<'_>) -> bool {
        let width = operand
            .text
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .count();
        self.column() + width + 4 > usize::from(self.options.line_width.max(16))
            || operator.leading.contains('\n')
    }

    fn finish(self) -> String {
        self.output
    }
}

fn space_between(left: Lexeme<'_>, right: Lexeme<'_>) -> bool {
    if matches!(right.text, ")" | "]" | "," | ";" | "." | "%" | ".." | ">>")
        || matches!(left.text, "(" | "[" | "." | "%" | ".." | "<<")
    {
        return false;
    }
    if right.text == "(" {
        return left.any_word(&[
            "IN", "INSERT", "VALUES", "AND", "OR", "ON", "AS", "USING", "WHERE", "WHEN", "IF",
            "ELSIF",
        ]) || !right.leading.is_empty()
            || matches!(left.text, ":=" | "=" | "=>");
    }
    if right.text == "+" && left.kind == TokenKind::Word {
        let exponent = left.text.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && left.text.ends_with(['e', 'E']);
        if !exponent {
            return true;
        }
    }
    if right.kind == TokenKind::Literal && left.any_word(&["DATE", "TIMESTAMP", "INTERVAL"]) {
        return true;
    }
    if matches!(left.text, "+" | "-")
        && !left.leading.is_empty()
        && right.kind == TokenKind::Word
        && right
            .text
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_digit)
    {
        return false;
    }
    !right.leading.is_empty()
        || matches!(left.text, "," | ";" | ":=" | "=" | "=>" | "||" | "*")
        || matches!(right.text, ":=" | "=" | "=>" | "||" | "*")
}

fn inline_width(tokens: &[Lexeme<'_>]) -> usize {
    tokens.first().map_or(0, |token| token.text.chars().count())
        + tokens
            .windows(2)
            .map(|pair| pair[1].text.chars().count() + usize::from(space_between(pair[0], pair[1])))
            .sum::<usize>()
}

fn outer_tokens(tokens: &[Lexeme<'_>]) -> impl Iterator<Item = usize> {
    let mut parentheses = 0_usize;
    let mut cases = 0_usize;
    tokens
        .iter()
        .enumerate()
        .filter_map(move |(index, &token)| {
            let outer = parentheses == 0 && cases == 0;
            if token.text == "(" {
                parentheses += 1;
            } else if token.text == ")" {
                parentheses = parentheses.saturating_sub(1);
            } else if token.word("CASE") {
                cases += 1;
            } else if token.word("END") {
                cases = cases.saturating_sub(1);
            }
            outer.then_some(index)
        })
}

fn comma_items(tokens: &[Lexeme<'_>], range: Range<usize>) -> Vec<Range<usize>> {
    let mut start = range.start;
    let first = range.start;
    let end = range.end;
    outer_tokens(&tokens[range])
        .map(|index| index + first)
        .filter(|&index| tokens[index].text == ",")
        .chain(std::iter::once(end))
        .filter_map(|end| {
            let item = (start < end).then_some(start..end);
            start = end + 1;
            item
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_original_formatting_for_representative_sql_and_plsql() {
        for (source, expected) in [
            (
                include_str!("../../tests/fixtures/sqltools-r41/exceptions.sql"),
                include_str!("../../tests/fixtures/sqltools-r41/exceptions.good"),
            ),
            (
                include_str!("../../tests/fixtures/sqltools-r41/predicate.sql"),
                include_str!("../../tests/fixtures/sqltools-r41/predicate.good"),
            ),
            (
                include_str!("../../tests/fixtures/sqltools-r41/join.sql"),
                include_str!("../../tests/fixtures/sqltools-r41/join.good"),
            ),
        ] {
            assert_ne!(source, expected);
            assert_eq!(format_sql(source), expected);
            assert_eq!(format_sql(expected), expected);
        }
    }

    #[test]
    fn matches_the_complete_original_update_and_delete_fixtures() {
        for (source, expected) in [
            (
                include_str!("../../tests/fixtures/sqltools-r41/update.sql"),
                include_str!("../../tests/fixtures/sqltools-r41/update.good"),
            ),
            (
                include_str!("../../tests/fixtures/sqltools-r41/delete.sql"),
                include_str!("../../tests/fixtures/sqltools-r41/delete.good"),
            ),
        ] {
            let output = format_sql(source);
            assert_eq!(
                output.trim_end_matches('\n'),
                expected.trim_end_matches('\n')
            );
            assert_eq!(output.ends_with('\n'), source.ends_with('\n'));
            assert!(same_tokens(&lex(source), &output, FormatOptions::default()));
            assert_eq!(format_sql(&output), output);
        }
    }

    #[test]
    fn delete_returning_preserves_the_existing_tokens_around_a_separate_terminator() {
        let source = "delete from demo returning a,b,c,d,e,f into :a,:b,:c,:d,:e,:f\n;";
        let output = format_sql(source);
        assert!(output.ends_with(":f;"));
        assert!(same_tokens(&lex(source), &output, FormatOptions::default()));
    }

    #[test]
    fn matches_the_complete_original_merge_fixture_with_linked_bricks() {
        let source = include_str!("../../tests/fixtures/sqltools-r41/merge.sql");
        let expected = include_str!("../../tests/fixtures/sqltools-r41/merge.good");
        let options = FormatOptions {
            items_per_row: 10,
            brick_lists: true,
            ..FormatOptions::default()
        };
        let output = format_sql_with_options(source, options);
        assert!(output.contains("\n\n\nMERGE INTO people_target pt"));
        let legacy_spacing = output.replacen(
            "\n\n\nMERGE INTO people_target pt",
            "\n\nMERGE INTO people_target pt",
            1,
        );
        assert_eq!(
            legacy_spacing.trim_end_matches('\n'),
            expected.trim_end_matches('\n')
        );
        assert!(same_tokens(&lex(source), &output, options));
        assert_eq!(format_sql_with_options(&output, options), output);
    }

    #[test]
    fn matches_both_original_insert_profiles_with_source_statement_spacing() {
        const DIVIDER: &str =
            "--------------------------------------------------------------------------------";
        let source = include_str!("../../tests/fixtures/sqltools-r41/insert.sql");
        for (brick_lists, golden) in [
            (
                false,
                include_str!("../../tests/fixtures/sqltools-r41/insert.good"),
            ),
            (
                true,
                include_str!("../../tests/fixtures/sqltools-r41/insert.brick.good"),
            ),
        ] {
            let options = FormatOptions {
                brick_lists,
                items_per_row: 10,
                ..FormatOptions::default()
            };
            let expected = golden
                .replacen("\n\nINSERT INTO bonuses", "\n\n\nINSERT INTO bonuses", 1)
                .replacen(
                    "\n\nINSERT INTO employees(",
                    "\n\n\nINSERT INTO employees(",
                    1,
                )
                .replacen(
                    &format!("\n\n{DIVIDER}\nINSERT ALL"),
                    &format!("\n\n\n{DIVIDER}\n\nINSERT ALL"),
                    1,
                )
                .replacen("\n\nINSERT INTO people(", "\n\n\nINSERT INTO people(", 1);
            let output = format_sql_with_options(source, options);
            assert_eq!(
                output.trim_end_matches('\n'),
                expected.trim_end_matches('\n')
            );
            assert!(same_tokens(&lex(source), &output, options));
            assert_eq!(format_sql_with_options(&output, options), output);
        }
    }

    #[test]
    fn matches_all_select_statements_in_both_original_profiles() {
        let source = include_str!("../../tests/fixtures/sqltools-r41/select.sql");
        let mut outputs = Vec::new();
        for (brick_lists, golden) in [
            (
                false,
                include_str!("../../tests/fixtures/sqltools-r41/select.good"),
            ),
            (
                true,
                include_str!("../../tests/fixtures/sqltools-r41/select.brick.good"),
            ),
        ] {
            let options = FormatOptions {
                brick_lists,
                compact_selects: true,
                items_per_row: 10,
                ..FormatOptions::default()
            };
            let output = format_sql_with_options(source, options);
            assert!(same_tokens(&lex(source), &output, options));
            assert_eq!(format_sql_with_options(&output, options), output);
            let expected = super::super::split(golden);
            let actual = super::super::split(&output);
            assert_eq!(actual.len(), expected.len());
            assert_eq!(actual.len(), 41);
            for index in 0..actual.len() {
                assert_eq!(
                    actual[index].text(&output),
                    expected[index].text(golden),
                    "SELECT fixture statement {}",
                    index + 1
                );
            }
            outputs.push(output);
        }
        assert_ne!(outputs[0], outputs[1]);
    }

    #[test]
    fn reindents_select_comments_and_preserves_literals_hints_and_selection_indent() {
        let source = concat!(
            "  select /*+ index(t)\r\n     full(v) */\r\n",
            "    id,\r\n",
            "    /* comment\r\n",
            "      continued  text\r\n",
            "    */\r\n",
            "    q'[payload\r\n      stays here]'\r\n",
            "  from tab;\r\n",
        );
        let output = format_sql(source);
        assert!(output.starts_with("select /*+ index(t)\r\n     full(v) */\r\n"));
        assert!(output.contains("  /* comment\r\n    continued  text\r\n  */"));
        assert!(output.contains("q'[payload\r\n      stays here]'"));
        assert_eq!(format_sql(&output), output);
        assert!(same_tokens(&lex(source), &output, FormatOptions::default()));

        let selection = source.find("select").unwrap()..source.rfind(';').unwrap() + 1;
        let replacement = format_sql_selection(source, selection);
        assert!(replacement.contains("\r\n    /* comment\r\n      continued  text\r\n    */"));
        assert!(replacement.ends_with("\r\n  from tab;"));
    }

    #[test]
    fn verifies_both_original_plsql_profiles_without_changing_tokens() {
        let source = include_str!("../../tests/fixtures/sqltools-r41/plsql.sql");
        for (brick_lists, golden) in [
            (
                false,
                include_str!("../../tests/fixtures/sqltools-r41/plsql.good"),
            ),
            (
                true,
                include_str!("../../tests/fixtures/sqltools-r41/plsql.brick.good"),
            ),
        ] {
            let options = FormatOptions {
                brick_lists,
                compact_selects: true,
                items_per_row: 10,
                ..FormatOptions::default()
            };
            let output = format_sql_with_options(source, options);
            assert!(same_tokens(&lex(source), &output, options));
            assert_eq!(format_sql_with_options(&output, options), output);
            let expected = super::super::split(golden);
            let actual = super::super::split(&output);
            assert_eq!(expected.len(), 45);
            assert_eq!(actual.len(), expected.len());
            for index in 0..expected.len() {
                assert_eq!(
                    actual[index].text(&output),
                    expected[index].text(golden),
                    "PL/SQL fixture statement {}",
                    index + 1
                );
            }
        }
    }

    #[test]
    fn plsql_spacing_settings_apply_to_nested_blocks_and_comments() {
        let source = "create package body p as procedure a is begin null; insert into t values (1); if x then null; end if; -- body\n null; end a; procedure b is begin null; end b; end p;\n/\n";
        let options = FormatOptions {
            plsql: PlsqlOptions {
                separate_declarations: false,
                separate_subprograms: false,
                separate_control_flow: false,
                separate_dml: false,
                blank_before_comments: false,
                blank_after_unit_header: false,
            },
            ..FormatOptions::default()
        };
        let compact = format_sql_with_options(source, options);
        let standard = format_sql(source);
        assert!(!compact.contains("\n\n"));
        assert!(standard.contains("end a;\n\n  procedure b"));
        assert!(standard.contains("null;\n\n    insert into t"));
        assert_eq!(format_sql_with_options(&compact, options), compact);
        assert!(same_tokens(&lex(source), &compact, options));
    }

    #[test]
    fn separates_type_specifications_and_constructor_bodies_without_a_slash_between_them() {
        let source = "create type t as object (id number, constructor function t return self as result);\ncreate type body t as constructor function t return self as result is begin return; end; end;\n/\n";
        let expected = "create type t as object (\n\n  id number,\n\n  constructor function t return self as result\n\n);\ncreate type body t as\n\n  constructor function t return self as result is\n  begin\n    return;\n  end;\n\nend;\n/\n";
        let units = super::super::split(source);
        assert_eq!(units.len(), 2);
        assert!(units[0].text(source).ends_with("as result)"));
        assert!(units[1].text(source).ends_with("end; end;"));
        assert_eq!(format_sql(source), expected);
    }

    #[test]
    fn bypasses_nested_conditional_directives_and_resumes_in_the_same_block() {
        let directive = "$IF $$feature $THEN\n      custom   syntax(q'[; $END]');\n      $ERROR 'nested' $END\n    $ELSE\n      null;\n    $END  -- keep";
        let source = format!("begin\n  {directive}\n  insert into t values (1);\nend;\n/\n");
        let expected = format!("begin\n  {directive}\n  insert into t\n    values (1);\nend;\n/\n");
        assert_eq!(format_sql(&source), expected);

        let malformed = "begin\n  $IF $$feature $THEN\n  null;\nend;\n/\n";
        assert_eq!(
            format_sql(&format!("{malformed}select 1 from dual;")),
            format!("{malformed}select 1\nfrom dual;")
        );
    }

    #[test]
    fn formats_only_the_selected_forall_statement() {
        let prefix = "begin\n  ";
        let body = "forall i in ids.first..ids.last save exceptions insert into t values (ids(i));";
        let source = format!("{prefix}{body}\nend;\n/\n");
        assert_eq!(
            format_sql_selection(&source, prefix.len()..prefix.len() + body.len()),
            "forall i in ids.first..ids.last save exceptions\n    insert into t\n      values (ids(i));"
        );
    }

    #[test]
    fn recovers_after_an_opaque_statement_missing_its_terminator() {
        let source = "begin\nif x = 1 then\n  vendor   syntax\nend if;\ninsert into t values (1);\nend;\n/\n";
        let expected = "begin\n  if x = 1 then\n    vendor   syntax\n  end if;\n\n  insert into t\n    values (1);\nend;\n/\n";
        assert_eq!(format_sql(source), expected);
    }

    #[test]
    fn keeps_with_plsql_routine_bodies_verbatim_and_resumes_after_the_slash() {
        let unit = "with function f return number is\n begin  return 1; end;\n select  f()  from dual;\n/\n";
        assert_eq!(
            format_sql(&format!("{unit}select 2 from dual;")),
            format!("{unit}select 2\nfrom dual;")
        );
    }

    #[test]
    fn aligns_record_fields_and_keeps_short_collection_declarations_together() {
        let source = "declare type t is\nrecord(id number, long_name varchar2(50) default q'[a,b]');\ntype t_list is\ntable of t;\nbegin null; end;\n/\n";
        let expected = "declare\n  type t is record (\n    id        number,\n    long_name varchar2(50) default q'[a,b]'\n  );\n\n  type t_list is table of t;\nbegin\n  null;\nend;\n/\n";
        assert_eq!(format_sql(source), expected);
        assert_eq!(format_sql(expected), expected);
    }

    #[test]
    fn wraps_selected_plsql_concatenation_without_splitting_literals() {
        let options = FormatOptions {
            line_width: 26,
            ..FormatOptions::default()
        };
        let body = "msg := q'[literal || one]'||'second section';";
        let document = format!("begin\n  {body}\nend;\n/\n");
        let start = document.find(body).unwrap();
        assert_eq!(
            format_sql_selection_with_options(&document, start..start + body.len(), options),
            "msg := q'[literal || one]'\n    || 'second section';"
        );
    }

    #[test]
    fn compound_trigger_indents_each_timing_section_and_its_statements() {
        let source = "create or replace trigger demo for insert on t compound trigger before statement is begin null; end before statement; after each row is begin insert into audit values (:new.id); end after each row; end demo;\n/\n";
        let expected = concat!(
            "create or replace trigger demo for insert on t\n",
            "compound trigger\n",
            "  before statement is\n",
            "  begin\n",
            "    null;\n",
            "  end before statement;\n\n",
            "  after each row is\n",
            "  begin\n",
            "    insert into audit\n",
            "      values (:new.id);\n",
            "  end after each row;\n",
            "end demo;\n/\n",
        );
        assert_eq!(format_sql(source), expected);
        assert_eq!(format_sql(expected), expected);
    }

    #[test]
    fn formats_selected_fragments_and_leaves_surrounding_tokens_and_literals_intact() {
        let source = "begin\n    if x > 1 then null; else return; end if;\n    val := q'[x if  there]';\nend;\n/";
        let start = source.find("if x").unwrap();
        let end = source.find("\n    val").unwrap();
        let original = source.to_owned();
        let formatted = format_sql_selection(source, start..end);
        assert_eq!(
            formatted,
            "if x > 1 then\n      null;\n    else\n      return;\n    end if;"
        );
        let mut result = original;
        result.replace_range(start..end, &formatted);
        assert_eq!(&result[..start], &source[..start]);
        assert!(result.ends_with(&source[end..]));

        let split = source.find("if  there").unwrap();
        assert_eq!(format_sql_selection(source, split..split + 9), "if  there");
        let cursor = "cursor c is select department_id from emp;";
        let document = format!("declare {cursor} begin null; end;\n/");
        assert_eq!(
            format_sql_selection(&document, 8..8 + cursor.len()),
            "cursor c is\n  select department_id\n  from emp;"
        );
    }

    #[test]
    fn formats_complete_parts_of_a_partial_block_without_closing_the_fragment() {
        let fragment = "arg   ); if  flag then n  :=  1;\r\n      process(  unfinished";
        let source = format!(
            "begin\r\n  process(first, {fragment}\r\n      , 2);\r\n  end if;\r\nend;\r\n/"
        );
        let start = source.find(fragment).unwrap();
        let end = start + fragment.len();
        let replacement = format_sql_selection(&source, start..end);
        assert_eq!(
            replacement,
            "arg   );\r\n  if flag then\r\n    n := 1;\r\n      process(  unfinished"
        );
        let mut edited = source.clone();
        edited.replace_range(start..end, &replacement);
        assert!(edited.starts_with(&source[..start]));
        assert!(edited.ends_with(&source[end..]));
    }

    #[test]
    fn formats_orphan_clauses_and_preserves_partial_declarations_and_operators() {
        let branch = "elsif  present then value   :=  1; end if";
        let source = format!("begin\n  if missing then null;\n  {branch};\nend;\n/");
        let start = source.find(branch).unwrap();
        assert_eq!(
            format_sql_selection(&source, start..start + branch.len()),
            "elsif present then\n    value := 1;\n  end if"
        );
        let declaration = "cursor c is select    x from t";
        let source = format!("declare\n  {declaration};\nbegin null; end;\n/");
        let start = source.find(declaration).unwrap();
        assert_eq!(
            format_sql_selection(&source, start..start + declaration.len()),
            declaration
        );
        let source = "begin x := a ||  b; end;";
        let start = source.find("||").unwrap() + 1;
        let end = source.find(';').unwrap() + 1;
        assert_eq!(format_sql_selection(source, start..end), "|  b;");
    }

    #[test]
    fn keeps_unsupported_units_and_resumes_after_explicit_statement_boundaries() {
        let unsupported = "create    view v as select  n from t;\r\n\r\nbegin\r\n  $if debug $then vendor   syntax; $end\r\nend;\r\n/\r\n";
        let source = format!(
            "{unsupported}with c as (select q'[a;\r\n b]' txt from dual) select nq'{{a||b}}' || c.txt from c;\r\n"
        );
        let expected = format!(
            "{unsupported}with c as (\r\n  select q'[a;\r\n b]' txt\r\n  from dual\r\n)\r\nselect nq'{{a||b}}' || c.txt\r\nfrom c;\r\n"
        );
        let output = format_sql(&source);
        assert_eq!(output, expected);
        assert!(same_tokens(
            &lex(&source),
            &output,
            FormatOptions::default()
        ));
    }

    #[test]
    fn keeps_lexical_adjacency_in_numbers_and_operators() {
        let source = "select 1.2e-4, :\"Mixed\", employee_id%type, q'!a  b!' from old_table where a<>b and c = 1;";
        let formatted = format_sql(source);
        assert_ne!(formatted, source);
        assert!(formatted.contains("1.2e-4"));
        assert!(formatted.contains("a<>b"));
        assert!(formatted.contains("q'!a  b!'"));
        assert!(same_tokens(
            &lex(source),
            &formatted,
            FormatOptions::default()
        ));
    }

    #[test]
    fn keeps_opaque_statement_trivia_and_resumes_inside_the_same_block() {
        let source = "begin null; -- This stays attached to this block\n future_extension  abc\t(1,   2); if n>0 then null; end if; end;\n/";
        let expected = concat!(
            "begin\n",
            "  null;\n\n",
            "  -- This stays attached to this block\n",
            "  future_extension  abc\t(1,   2);\n\n",
            "  if n>0 then\n",
            "    null;\n",
            "  end if;\n",
            "end;\n/",
        );
        assert_eq!(format_sql(source), expected);
        assert_eq!(format_sql(expected), expected);
    }

    #[test]
    fn applies_matching_row_breaks_to_merge_insert_columns_and_values() {
        let source = "merge into t using src s on (t.a=s.a) when not matched then insert(a,b,c,d,e) values(s.a,coalesce(s.b,0),q'[a,b]',s.d,nq'!x!');";
        let expected = concat!(
            "merge into t\n",
            "  using src s\n",
            "  on (t.a = s.a)\n",
            "  when not matched then\n",
            "    insert (\n",
            "        a, b, c,\n",
            "        d, e\n",
            "      )\n",
            "      values (\n",
            "        s.a, coalesce(s.b, 0), q'[a,b]',\n",
            "        s.d, nq'!x!'\n",
            "      );",
        );
        assert_eq!(format_sql(source), expected);
        assert_eq!(format_sql(expected), expected);
    }

    #[test]
    fn formats_nested_package_routines_cursor_queries_and_control_blocks() {
        let source = "create or replace package body p as procedure run(p_id number) is cursor items is select id from demo where id = p_id; begin for i in 1..3 loop if i = 2 then null; end if; end loop; exception when others then raise; end run; end p;\n/\n";
        let expected = concat!(
            "create or replace package body p as\n\n",
            "  procedure run (p_id number) is\n",
            "    cursor items is\n",
            "      select id\n",
            "      from demo\n",
            "      where id = p_id;\n",
            "  begin\n",
            "    for i in 1..3 loop\n",
            "      if i = 2 then\n",
            "        null;\n",
            "      end if;\n",
            "    end loop;\n",
            "  exception\n",
            "    when others then\n",
            "      raise;\n",
            "  end run;\n\n",
            "end p;\n/\n",
        );
        assert_eq!(format_sql(source), expected);
        assert_eq!(format_sql(expected), expected);
    }

    #[test]
    fn applies_sql_settings_without_renaming_quoted_aliases_or_cast_types() {
        let source = "select CAST(n AS NUMBER) AS TOTAL, n AS \"Preserve\", n AS RAW from t;";
        let options = FormatOptions {
            indent_width: 4,
            items_per_row: 2,
            keep_first_projection_inline: true,
            lowercase_aliases: true,
            ..FormatOptions::default()
        };
        let expected = "select CAST(n AS NUMBER) AS total,\n    n                 AS \"Preserve\",\n    n                 AS raw\nfrom t;";
        assert_eq!(format_sql_with_options(source, options), expected);
        assert_eq!(format_sql_with_options(expected, options), expected);
        assert_eq!(
            format_sql_with_options("select CUSTOMER_ID CUSTOMER from clients;", options),
            "select CUSTOMER_ID customer\nfrom clients;"
        );
        assert_eq!(
            format_sql_with_options("select distinct CUSTOMER_ID from clients;", options),
            "select distinct CUSTOMER_ID\nfrom clients;"
        );

        let merge = "merge into t using src s on (t.a=s.a) when not matched then insert (a,b,c,d) values (1,2,3,4);";
        let options = FormatOptions {
            linked_merge_lists: false,
            ..FormatOptions::default()
        };
        assert!(format_sql_with_options(merge, options).contains("insert (a, b, c, d)"));
    }

    #[test]
    fn wraps_sql_concatenation_at_the_configured_width() {
        let source = "select q'[a,b]' || 'fghij' || 'klmn' from dual;";
        let options = FormatOptions {
            line_width: 19,
            ..FormatOptions::default()
        };
        let expected = "select q'[a,b]'\n  || 'fghij'\n  || 'klmn'\nfrom dual;";
        assert_eq!(format_sql_with_options(source, options), expected);
        assert_eq!(format_sql_with_options(expected, options), expected);
    }
}
