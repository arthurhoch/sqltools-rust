mod brick;
mod delete;
mod plsql;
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
    pub linked_merge_lists: bool,
    pub keep_first_projection_inline: bool,
    pub lowercase_aliases: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            indent_width: 2,
            line_width: 80,
            items_per_row: 3,
            linked_merge_lists: true,
            keep_first_projection_inline: false,
            lowercase_aliases: false,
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
    if range.start == 0 && range.end == source.len() {
        return format_sql_with_options(source, options);
    }
    let cuts_token = tokens(source)
        .take_while(|token| token.bytes.start < range.end)
        .filter(|token| token.kind != TokenKind::Whitespace)
        .any(|token| {
            token.bytes.start < range.start && range.start < token.bytes.end
                || token.bytes.start < range.end && range.end < token.bytes.end
        });
    if cuts_token {
        return selection.to_owned();
    }

    let inner = selection.trim();
    let start = selection.len() - selection.trim_start().len();
    if !inner.is_empty() {
        let lexemes = lex(inner);
        if plsql::is_fragment(&lexemes)
            && let Some(formatted) = plsql::format(
                &lexemes,
                line_ending(source),
                indentation(source, range.start + start),
                options,
                true,
            )
            && same_tokens(&lexemes, &formatted, options)
        {
            let end = start + inner.len();
            return format!("{}{formatted}{}", &selection[..start], &selection[end..]);
        }
    }
    format_statements(selection, source, range.start, options)
}

fn format_statements(
    text: &str,
    source: &str,
    source_offset: usize,
    options: FormatOptions,
) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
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
            .is_some_and(|token| token.any_word(&["DELETE", "MERGE"]))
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
        let base = leading_columns(&source[line_start..start]);
        let formatted = if plsql::is_unit(&lexemes) {
            plsql::format(&lexemes, eol, base, options, false)
        } else {
            sql::format(&lexemes, eol, base, options)
        };
        if let Some(formatted) = formatted.filter(|result| same_tokens(&lexemes, result, options)) {
            output.push_str(&text[copied..bytes.start]);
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
                    || options.lowercase_aliases
                        && original.kind == TokenKind::Word
                        && original.text.eq_ignore_ascii_case(formatted.text))
        })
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
            && matches!(
                &source[last_start..end],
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
    KeepLine,
    Line,
    OneLine,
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
            if matches!(gap, Gap::Line | Gap::OneLine | Gap::LineAt(_))
                || previous.text.starts_with("--")
                || line_count > 1
                || line_count != 0 && matches!(gap, Gap::KeepLine)
            {
                if line_count == 0 {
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
    !right.leading.is_empty()
        || matches!(left.text, "," | ";" | ":=" | "=" | "=>" | "||")
        || matches!(right.text, ":=" | "=" | "=>" | "||")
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
    fn compound_trigger_indents_each_timing_section_and_its_statements() {
        let source = "create or replace trigger demo for insert on t compound trigger before statement is begin null; end before statement; after each row is begin insert into audit values (:new.id); end after each row; end demo;\n/\n";
        let expected = concat!(
            "create or replace trigger demo for insert on t\n",
            "compound trigger\n",
            "  before statement is\n",
            "  begin\n",
            "    null;\n",
            "  end before statement;\n",
            "  after each row is\n",
            "  begin\n",
            "    insert into audit\n",
            "    values (:new.id);\n",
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
        let unknown = "cursor c is select department_id from emp;";
        let document = format!("declare {unknown} begin null; end;\n/");
        assert_eq!(
            format_sql_selection(&document, 8..8 + unknown.len()),
            unknown
        );
    }

    #[test]
    fn keeps_unsupported_units_and_resumes_after_explicit_statement_boundaries() {
        let unsupported = "create    view v as select  n from t;\r\n\r\nbegin\r\n  $if debug $then null; $end\r\nend;\r\n/\r\n";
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
            "  null;\n",
            "  -- This stays attached to this block\n",
            "  future_extension  abc\t(1,   2);\n",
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
            "create or replace package body p as\n",
            "  procedure run(p_id number) is\n",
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
            "  end run;\n",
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
        let expected =
            "select CAST(n AS NUMBER) AS total,\n    n AS \"Preserve\",\n    n AS raw\nfrom t;";
        assert_eq!(format_sql_with_options(source, options), expected);
        assert_eq!(format_sql_with_options(expected, options), expected);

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
