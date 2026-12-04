//! Lexical worksheet operations. Oracle remains responsible for SQL parsing.

mod format;
mod matching;
mod outline;

use std::{borrow::Cow, collections::BTreeMap, ops::Range};

pub use format::{
    FormatOptions, PlsqlOptions, format_sql_selection_with_options, format_sql_with_options,
};
pub(crate) use matching::{folding_ranges, matching_token};
pub(crate) use outline::{OutlineItem, outline_is_complete, outline_items};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Whitespace,
    Comment,
    Literal,
    Identifier,
    Word,
    Bind,
    Symbol,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub bytes: Range<usize>,
}

pub fn tokens(text: &str) -> impl Iterator<Item = Token> + '_ {
    let mut offset = 0;
    std::iter::from_fn(move || {
        let token = next_token(text, offset)?;
        offset = token.bytes.end;
        Some(token)
    })
}

fn next_token(text: &str, start: usize) -> Option<Token> {
    use TokenKind::*;

    let rest = text.get(start..)?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    let second = chars.next();
    let (kind, len) = if first.is_whitespace() {
        (Whitespace, prefix_len(rest, char::is_whitespace))
    } else if rest.starts_with("--") {
        (Comment, rest.find('\n').unwrap_or(rest.len()))
    } else if let Some(comment) = rest.strip_prefix("/*") {
        (
            Comment,
            comment.find("*/").map_or(rest.len(), |end| end + 4),
        )
    } else if let Some((prefix, closing)) = alternative_quote(rest) {
        let delimiter = format!("{closing}'");
        let len = rest[prefix..]
            .find(&delimiter)
            .map_or(rest.len(), |end| prefix + end + delimiter.len());
        (Literal, len)
    } else if first == '\'' || first == '"' {
        let kind = if first == '\'' { Literal } else { Identifier };
        (kind, quoted_len(rest, first))
    } else if matches!(first, 'n' | 'N') && second == Some('\'') {
        (Literal, 1 + quoted_len(&rest[1..], '\''))
    } else if first == ':' && second == Some('"') {
        (Bind, 1 + quoted_len(&rest[1..], '"'))
    } else if first == ':' && second.is_some_and(word_char) {
        (Bind, 1 + prefix_len(&rest[1..], word_char))
    } else if word_char(first) {
        (Word, prefix_len(rest, word_char))
    } else {
        (Symbol, first.len_utf8())
    };
    Some(Token {
        kind,
        bytes: start..start + len,
    })
}

fn prefix_len(text: &str, predicate: impl Fn(char) -> bool) -> usize {
    text.find(|c| !predicate(c)).unwrap_or(text.len())
}

fn quoted_len(text: &str, quote: char) -> usize {
    quoted_end(text, quote).unwrap_or(text.len())
}

fn quoted_end(text: &str, quote: char) -> Option<usize> {
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((index, character)) = chars.next() {
        if character == quote && chars.next_if(|&(_, next)| next == quote).is_none() {
            return Some(index + quote.len_utf8());
        }
    }
    None
}

fn alternative_quote(text: &str) -> Option<(usize, char)> {
    let prefix = match text.as_bytes() {
        [b'q' | b'Q', b'\'', ..] => 2,
        [b'n' | b'N', b'q' | b'Q', b'\'', ..] => 3,
        _ => return None,
    };
    let delimiter = text[prefix..].chars().next()?;
    let closing = match delimiter {
        '[' => ']',
        '(' => ')',
        '{' => '}',
        '<' => '>',
        other => other,
    };
    Some((prefix + delimiter.len_utf8(), closing))
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '#')
}

pub fn is_keyword(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "ADD"
            | "ALL"
            | "ALTER"
            | "AND"
            | "AS"
            | "ASC"
            | "BEGIN"
            | "BETWEEN"
            | "BODY"
            | "BY"
            | "CASE"
            | "CHECK"
            | "COMMIT"
            | "CONNECT"
            | "CONSTRAINT"
            | "CREATE"
            | "CURSOR"
            | "DECLARE"
            | "DEFAULT"
            | "DELETE"
            | "DESC"
            | "DISTINCT"
            | "DROP"
            | "DUAL"
            | "ELSE"
            | "ELSIF"
            | "END"
            | "EXCEPTION"
            | "EXISTS"
            | "FETCH"
            | "FOR"
            | "FROM"
            | "FUNCTION"
            | "GRANT"
            | "GROUP"
            | "HAVING"
            | "IF"
            | "IN"
            | "INDEX"
            | "INNER"
            | "INSERT"
            | "INTO"
            | "IS"
            | "JOIN"
            | "LEFT"
            | "LIKE"
            | "LOOP"
            | "MERGE"
            | "MINUS"
            | "NOT"
            | "NULL"
            | "NUMBER"
            | "OF"
            | "ON"
            | "OR"
            | "ORDER"
            | "OUT"
            | "OUTER"
            | "PACKAGE"
            | "PARTITION"
            | "PRAGMA"
            | "PRIMARY"
            | "PROCEDURE"
            | "RAISE"
            | "REFERENCES"
            | "REPLACE"
            | "RETURN"
            | "RETURNING"
            | "RIGHT"
            | "ROLLBACK"
            | "ROWNUM"
            | "SELECT"
            | "SEQUENCE"
            | "SET"
            | "START"
            | "TABLE"
            | "THEN"
            | "TRIGGER"
            | "TRUNCATE"
            | "TYPE"
            | "UNION"
            | "UNIQUE"
            | "UPDATE"
            | "USING"
            | "VALUES"
            | "VARCHAR2"
            | "VIEW"
            | "WHEN"
            | "WHERE"
            | "WHILE"
            | "WITH"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Sql,
    Remark,
    Prompt,
    Define,
    Undefine,
    Variable,
    Print,
    Execute,
    Connect,
    Disconnect,
    Set,
    Show,
    Describe,
    Unsupported,
}

impl Command {
    fn from_token(first: &str) -> Option<Self> {
        Some(match first {
            "REM" | "REMA" | "REMAR" | "REMARK" => Self::Remark,
            "PRO" | "PROM" | "PROMP" | "PROMPT" => Self::Prompt,
            "DEF" | "DEFI" | "DEFIN" | "DEFINE" => Self::Define,
            "UNDEF" | "UNDEFI" | "UNDEFIN" | "UNDEFINE" => Self::Undefine,
            "VAR" | "VARI" | "VARIA" | "VARIAB" | "VARIABL" | "VARIABLE" => Self::Variable,
            "PRI" | "PRIN" | "PRINT" => Self::Print,
            "EXEC" | "EXECU" | "EXECUT" | "EXECUTE" => Self::Execute,
            "CONN" | "CONNE" | "CONNEC" | "CONNECT" => Self::Connect,
            "DISC" | "DISCO" | "DISCON" | "DISCONN" | "DISCONNE" | "DISCONNEC" | "DISCONNECT" => {
                Self::Disconnect
            }
            "DESC" | "DESCR" | "DESCRI" | "DESCRIB" | "DESCRIBE" => Self::Describe,
            "SHO" | "SHOW" => Self::Show,
            "SET" => Self::Set,
            "@" => Self::Unsupported,
            _ if unsupported_client_command(first) => Self::Unsupported,
            _ => return None,
        })
    }
}

fn unsupported_client_command(token: &str) -> bool {
    [
        ("ACCEPT", 3),
        ("APPEND", 1),
        ("ARCHIVE", 7),
        ("ATTRIBUTE", 9),
        ("BREAK", 3),
        ("BTITLE", 3),
        ("CLEAR", 2),
        ("COLUMN", 3),
        ("COMPUTE", 4),
        ("COPY", 4),
        ("EXIT", 4),
        ("HELP", 4),
        ("HOST", 4),
        ("PAUSE", 3),
        ("QUIT", 4),
        ("RECOVER", 7),
        ("REPFOOTER", 9),
        ("REPHEADER", 9),
        ("RUN", 1),
        ("SHUTDOWN", 8),
        ("SPOOL", 3),
        ("START", 3),
        ("STARTUP", 7),
        ("TIMING", 6),
        ("TTITLE", 3),
        ("WHENEVER", 8),
    ]
    .iter()
    .any(|(keyword, minimum)| token.len() >= *minimum && keyword.starts_with(token))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub command: Command,
    pub bytes: Range<usize>,
    pub line: usize,
}

impl Statement {
    pub fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.bytes.clone()]
    }

    pub fn arguments<'a>(&self, source: &'a str) -> &'a str {
        arguments(self.text(source))
    }
}

pub(crate) fn arguments(text: &str) -> &str {
    text.find(char::is_whitespace)
        .map_or("", |offset| text[offset..].trim_start())
}

#[derive(Clone, Copy)]
enum Terminator {
    Semicolon,
    Slash,
    PlSql,
}

struct Pending {
    start: usize,
    line: usize,
    terminator: Terminator,
}

impl Pending {
    fn finish(self, source: &str, end: usize) -> Statement {
        let text = source[self.start..end].trim_end();
        let text = if matches!(self.terminator, Terminator::Slash) {
            without_trailing_semicolon(text)
        } else {
            text
        };
        Statement {
            command: Command::Sql,
            bytes: self.start..self.start + text.len(),
            line: self.line,
        }
    }
}

pub(crate) fn significant_tokens(source: &str) -> impl Iterator<Item = &str> {
    tokens(source)
        .filter(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|token| &source[token.bytes])
}

fn terminator(first: &str, rest: &str) -> Terminator {
    let is_routine = |value: &str| {
        value.eq_ignore_ascii_case("function") || value.eq_ignore_ascii_case("procedure")
    };
    if first.eq_ignore_ascii_case("begin")
        || first.eq_ignore_ascii_case("declare")
        || (first == "<" && rest.starts_with('<'))
    {
        Terminator::PlSql
    } else if first.eq_ignore_ascii_case("with") {
        if significant_tokens(rest).next().is_some_and(is_routine) {
            Terminator::Slash
        } else {
            Terminator::Semicolon
        }
    } else if first.eq_ignore_ascii_case("create") {
        let mut words = significant_tokens(rest);
        match words.find(|next| !is_create_modifier(next)) {
            Some(kind) if kind.eq_ignore_ascii_case("java") => Terminator::Slash,
            Some(kind) if kind.eq_ignore_ascii_case("type") => {
                if words
                    .next()
                    .is_some_and(|word| word.eq_ignore_ascii_case("body"))
                {
                    Terminator::PlSql
                } else {
                    Terminator::Semicolon
                }
            }
            Some(kind)
                if is_routine(kind)
                    || ["PACKAGE", "TRIGGER"]
                        .iter()
                        .any(|name| kind.eq_ignore_ascii_case(name)) =>
            {
                Terminator::PlSql
            }
            _ => Terminator::Semicolon,
        }
    } else {
        Terminator::Semicolon
    }
}

fn is_create_modifier(word: &str) -> bool {
    [
        "OR",
        "REPLACE",
        "EDITIONABLE",
        "NONEDITIONABLE",
        "AND",
        "COMPILE",
        "FORCE",
        "NOFORCE",
    ]
    .iter()
    .any(|modifier| word.eq_ignore_ascii_case(modifier))
}

fn without_trailing_semicolon(text: &str) -> &str {
    tokens(text)
        .filter(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment))
        .last()
        .filter(|token| &text[token.bytes.clone()] == ";")
        .map_or(text, |token| text[..token.bytes.start].trim_end())
}

pub fn split(source: &str) -> Vec<Statement> {
    statements(source).collect()
}

pub fn statements(source: &str) -> impl Iterator<Item = Statement> + '_ {
    use TokenKind::*;

    let mut pending: Option<Pending> = None;
    let mut offset = 0;
    let mut line = 1;
    let mut at_line_start = true;

    std::iter::from_fn(move || {
        while let Some(token) = next_token(source, offset) {
            let value = &source[token.bytes.clone()];
            let end = token.bytes.end;
            let mut consumed = end;
            let mut completed = None;
            let mut handled = matches!(token.kind, Whitespace | Comment);

            if value == "/" && at_line_start {
                let tail = source[end..].trim_start_matches([' ', '\t', '\r']);
                if tail.is_empty() || tail.starts_with('\n') {
                    completed = pending
                        .take()
                        .map(|statement| statement.finish(source, offset));
                    handled = true;
                }
            } else if pending.is_none()
                && (token.kind == Word || value == "@")
                && value.len() <= 10
                && let Some(command) = Command::from_token(&value.to_ascii_uppercase())
            {
                let line_end = source[end..].find('\n').map_or(source.len(), |n| end + n);
                let server_sql = command == Command::Set
                    && significant_tokens(&source[end..])
                        .next()
                        .is_some_and(|word| {
                            ["TRANSACTION", "CONSTRAINT", "CONSTRAINTS", "ROLE"]
                                .iter()
                                .any(|key| word.eq_ignore_ascii_case(key))
                        });
                if !server_sql {
                    completed = Some(Statement {
                        command,
                        bytes: offset..offset + source[offset..line_end].trim_end().len(),
                        line,
                    });
                    consumed = line_end;
                    handled = true;
                }
            }

            if !handled {
                if value == ";"
                    && pending.as_ref().is_none_or(|statement| {
                        matches!(statement.terminator, Terminator::Semicolon)
                    })
                {
                    completed = pending
                        .take()
                        .map(|statement| statement.finish(source, offset));
                } else {
                    pending.get_or_insert_with(|| Pending {
                        start: offset,
                        line,
                        terminator: terminator(value, &source[end..]),
                    });
                }
            }

            let slice = &source[offset..consumed];
            line += slice.bytes().filter(|&byte| byte == b'\n').count();
            if let Some((_, tail)) = slice.rsplit_once('\n') {
                at_line_start = tail.trim().is_empty();
            } else {
                at_line_start &= token.kind == Whitespace;
            }
            offset = consumed;
            if completed.is_some() {
                return completed;
            }
        }

        pending
            .take()
            .map(|statement| statement.finish(source, source.len()))
    })
}

pub fn at_cursor(source: &str, byte: usize) -> Option<Statement> {
    let (statement, _) = find_statement(&mut statements(source), byte)?;
    Some(statement)
}

pub(crate) fn step_at_cursor(source: &str, byte: usize) -> Option<(Statement, Option<usize>)> {
    let mut statements = statements(source);
    let (statement, next) = find_statement(&mut statements, byte)?;
    let next_line = next.or_else(|| statements.next()).map(|next| next.line);
    Some((statement, next_line))
}

fn find_statement(
    statements: &mut impl Iterator<Item = Statement>,
    byte: usize,
) -> Option<(Statement, Option<Statement>)> {
    let mut previous = None;
    for statement in statements {
        if statement.bytes.start > byte {
            return Some(match previous {
                Some(previous) => (previous, Some(statement)),
                None => (statement, None),
            });
        }
        if statement.bytes.end >= byte {
            return Some((statement, None));
        }
        previous = Some(statement);
    }
    previous.map(|statement| (statement, None))
}

pub fn char_to_byte(text: &str, character: usize) -> usize {
    text.char_indices()
        .nth(character)
        .map_or(text.len(), |(byte, _)| byte)
}

pub fn bind_name(token: &str) -> String {
    let name = token.trim_start_matches(':');
    if let Some(inner) = name.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        inner.replace("\"\"", "\"")
    } else {
        name.to_ascii_uppercase()
    }
}

pub(crate) fn substitute<'a, E>(
    text: &'a str,
    defines: &mut BTreeMap<String, String>,
    mut ask: impl FnMut(&str, usize) -> Result<String, E>,
) -> Result<Cow<'a, str>, E> {
    if !text.contains('&') {
        return Ok(Cow::Borrowed(text));
    }
    let mut expanded = String::with_capacity(text.len());
    let mut remaining = text;
    let mut line = 0;
    while let Some(index) = remaining.find('&') {
        let prefix = &remaining[..index];
        expanded.push_str(prefix);
        line += prefix.bytes().filter(|&byte| byte == b'\n').count();
        let after = &remaining[index + 1..];
        let variable = after.strip_prefix('&').unwrap_or(after);
        let len = prefix_len(variable, word_char);
        if len == 0 {
            expanded.push('&');
            remaining = after;
            continue;
        }
        let name = variable[..len].to_ascii_uppercase();
        if let Some(value) = defines.get(&name) {
            expanded.push_str(value);
        } else {
            let value = ask(&name, line)?;
            expanded.push_str(&value);
            if after.starts_with('&') {
                defines.insert(name, value);
            }
        }
        remaining = variable[len..]
            .strip_prefix('.')
            .unwrap_or(&variable[len..]);
    }
    expanded.push_str(remaining);
    Ok(Cow::Owned(expanded))
}

pub fn outline(text: &str) -> Vec<(usize, &str)> {
    outline_items(text)
        .into_iter()
        .map(|item| {
            let line = text[item.bytes].lines().next().unwrap_or_default();
            (item.line, line.trim())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_finds_the_next_command_from_statements_and_gaps() {
        let source = " -- before\nselect 1;\n\nbegin null; end;\n/\nPROMPT finished\n";
        let statements = split(source);
        assert_eq!(statements.len(), 3);
        for (position, current, next_line) in [
            (0, 0, Some(4)),
            (statements[0].bytes.end, 0, Some(4)),
            (source.find("begin").unwrap(), 1, Some(6)),
            (source.find("PROMPT").unwrap(), 2, None),
            (source.len(), 2, None),
        ] {
            assert_eq!(
                step_at_cursor(source, position),
                Some((statements[current].clone(), next_line))
            );
        }
        assert_eq!(step_at_cursor("-- comment only", 0), None);
    }

    #[test]
    fn splits_oracle_blocks_and_literals_without_breaking_inner_semicolons() {
        let source = "rem prepare 'unbalanced\r\n-- note\nselect q'[é; '' /]' from dual;\nCREATE OR REPLACE EDITIONABLE PACKAGE BODY P AS\n PROCEDURE X IS BEGIN NULL; END;\nEND;\n/\nDECLARE n NUMBER;\nBEGIN n := :v; END;\n/\nprompt Done\nselect 2;";
        let statements = split(source);
        assert_eq!(statements.len(), 6);
        assert_eq!(statements[0].command, Command::Remark);
        assert_eq!(statements[1].text(source), "select q'[é; '' /]' from dual");
        assert!(statements[2].text(source).ends_with("END;"));
        assert!(statements[3].text(source).ends_with("END;"));
        assert_eq!(statements[4].arguments(source), "Done");
        assert_eq!(statements[5].line, 12);
    }

    #[test]
    fn keeps_slashes_and_binds_in_the_correct_lexical_context() {
        let source = "select 10 / 2, :1, :\"Mixed\", ':ignored' from dual;\n/\nselect 1";
        let statements = split(source);
        assert_eq!(statements.len(), 2);
        let names: Vec<_> = tokens(source)
            .filter(|token| token.kind == TokenKind::Bind)
            .map(|token| bind_name(&source[token.bytes]))
            .collect();
        assert_eq!(names, ["1", "Mixed"]);
    }

    #[test]
    fn substitutes_explicit_defines_without_recursive_expansion() -> Result<(), String> {
        let mut defines =
            BTreeMap::from([("OWNER".into(), "SCOTT".into()), ("X".into(), "&X".into())]);
        let unexpected = |name: &str, _| Err(format!("Unexpected prompt for {name}."));
        assert_eq!(
            substitute("&owner..EMP &&x", &mut defines, unexpected)?,
            "SCOTT.EMP &X"
        );
        assert!(substitute("&missing", &mut defines, unexpected).is_err());
        Ok(())
    }

    #[test]
    fn preserves_client_abbreviations_and_server_set_statements() {
        let source = "set /* explanation\n continued */ transaction read only;\nset role none;\npro continue\nconnec credentials";
        let statements = split(source);
        assert_eq!(
            statements
                .iter()
                .map(|statement| statement.command)
                .collect::<Vec<_>>(),
            [
                Command::Sql,
                Command::Sql,
                Command::Prompt,
                Command::Connect
            ]
        );
        assert_eq!(statements[1].line, 3);
        assert_eq!(statements[2].arguments(source), "continue");
    }

    #[test]
    fn recognizes_unsupported_legacy_commands_without_consuming_the_next_line() {
        let script =
            "spo output.txt\n@@ including.sql\nwhenever sqlerror exit\nselect name from objects;";
        let statements = split(script);
        assert_eq!(
            statements
                .iter()
                .map(|statement| statement.command)
                .collect::<Vec<_>>(),
            [
                Command::Unsupported,
                Command::Unsupported,
                Command::Unsupported,
                Command::Sql
            ]
        );
        assert_eq!(statements[3].line, 4);
    }

    #[test]
    fn keeps_labelled_blocks_and_strips_with_query_terminators() {
        let source = "<<outer_block>>\nBEGIN\n NULL;\nEND;\n/\nWITH FUNCTION f RETURN NUMBER IS\nBEGIN RETURN 1; END;\nSELECT f() FROM dual;\n/\nSELECT 2;";
        let statements = split(source);
        assert_eq!(statements.len(), 3);
        assert!(statements[0].text(source).ends_with("END;"));
        assert!(statements[1].text(source).ends_with("SELECT f() FROM dual"));
        assert_eq!(statements[2].line, 10);
    }
}
