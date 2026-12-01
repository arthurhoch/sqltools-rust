//! Lexical worksheet operations. Oracle remains responsible for SQL parsing.

use std::{collections::BTreeMap, ops::Range};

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
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((index, character)) = chars.next() {
        if character == quote && chars.next_if(|&(_, next)| next == quote).is_none() {
            return index + 1;
        }
    }
    text.len()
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
}

impl Command {
    fn from_line(first: &str, remaining: &str) -> Option<Self> {
        let second = remaining.split_whitespace().next().unwrap_or_default();
        Some(match first {
            "REM" | "REMARK" => Self::Remark,
            "PROMPT" => Self::Prompt,
            "DEF" | "DEFINE" => Self::Define,
            "UNDEF" | "UNDEFINE" => Self::Undefine,
            "VAR" | "VARIABLE" => Self::Variable,
            "PRI" | "PRINT" => Self::Print,
            "EXEC" | "EXECUTE" => Self::Execute,
            "CONN" | "CONNECT" => Self::Connect,
            "DISC" | "DISCONNECT" => Self::Disconnect,
            "DESC" | "DESCRIBE" => Self::Describe,
            "SHOW" => Self::Show,
            "SET"
                if !matches!(
                    second.to_ascii_uppercase().as_str(),
                    "TRANSACTION" | "CONSTRAINT" | "CONSTRAINTS"
                ) =>
            {
                Self::Set
            }
            _ => return None,
        })
    }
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
        let value = self.text(source);
        value
            .find(char::is_whitespace)
            .map_or("", |offset| value[offset..].trim_start())
    }
}

struct Pending {
    start: usize,
    line: usize,
    header: Vec<String>,
}

impl Pending {
    fn plsql(&self) -> bool {
        let first = self.header.first().map(String::as_str);
        if matches!(first, Some("DECLARE" | "BEGIN")) {
            return true;
        }
        if first == Some("WITH") {
            return self
                .header
                .get(1)
                .is_some_and(|word| matches!(word.as_str(), "FUNCTION" | "PROCEDURE"));
        }
        if first != Some("CREATE") {
            return false;
        }
        matches!(
            self.header[1..]
                .iter()
                .find(|word| !matches!(
                    word.as_str(),
                    "OR" | "REPLACE"
                        | "EDITIONABLE"
                        | "NONEDITIONABLE"
                        | "AND"
                        | "COMPILE"
                        | "FORCE"
                        | "NOFORCE"
                ))
                .map(String::as_str),
            Some("FUNCTION" | "PROCEDURE" | "PACKAGE" | "TRIGGER" | "TYPE" | "JAVA")
        )
    }

    fn finish(self, source: &str, end: usize) -> Statement {
        Statement {
            command: Command::Sql,
            bytes: self.start..self.start + source[self.start..end].trim_end().len(),
            line: self.line,
        }
    }
}

pub fn split(source: &str) -> Vec<Statement> {
    use TokenKind::*;

    let mut result = Vec::new();
    let mut pending: Option<Pending> = None;
    let mut offset = 0;
    let mut line = 1;
    let mut at_line_start = true;

    while let Some(token) = next_token(source, offset) {
        let value = &source[token.bytes.clone()];
        let end = token.bytes.end;
        let mut consumed = end;
        let mut handled = matches!(token.kind, Whitespace | Comment);

        if (value == "/" && at_line_start) || (pending.is_none() && token.kind == Word) {
            let line_end = source[end..].find('\n').map_or(source.len(), |n| end + n);
            let rest = &source[end..line_end];
            if value == "/" && rest.trim().is_empty() {
                if let Some(statement) = pending.take() {
                    result.push(statement.finish(source, offset));
                }
                consumed = line_end;
                handled = true;
            } else if let Some(command) = Command::from_line(&value.to_ascii_uppercase(), rest) {
                result.push(Statement {
                    command,
                    bytes: offset..offset + source[offset..line_end].trim_end().len(),
                    line,
                });
                consumed = line_end;
                handled = true;
            }
        }

        if !handled {
            if value == ";" && !pending.as_ref().is_some_and(Pending::plsql) {
                if let Some(statement) = pending.take() {
                    result.push(statement.finish(source, offset));
                }
            } else {
                let statement = pending.get_or_insert_with(|| Pending {
                    start: offset,
                    line,
                    header: Vec::with_capacity(7),
                });
                if statement.header.len() < 7 {
                    statement.header.push(if value.len() < 25 {
                        value.to_ascii_uppercase()
                    } else {
                        String::new()
                    });
                }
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
    }

    if let Some(statement) = pending {
        result.push(statement.finish(source, source.len()));
    }
    result
}

pub fn at_cursor(source: &str, byte: usize) -> Option<Statement> {
    let mut previous = None;
    for statement in split(source) {
        if statement.bytes.start > byte {
            return previous.or(Some(statement));
        }
        if statement.bytes.end >= byte {
            return Some(statement);
        }
        previous = Some(statement);
    }
    previous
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

pub fn substitute(text: &str, defines: &BTreeMap<String, String>) -> Result<String, String> {
    let mut expanded = String::with_capacity(text.len());
    let mut remaining = text;
    while let Some(index) = remaining.find('&') {
        expanded.push_str(&remaining[..index]);
        let after = &remaining[index + 1..];
        let variable = after.strip_prefix('&').unwrap_or(after);
        let len = prefix_len(variable, word_char);
        if len == 0 {
            expanded.push('&');
            remaining = after;
            continue;
        }
        let name = variable[..len].to_ascii_uppercase();
        let value = defines
            .get(&name)
            .ok_or_else(|| format!("Define &{name} before running the script."))?;
        expanded.push_str(value);
        remaining = variable[len..]
            .strip_prefix('.')
            .unwrap_or(&variable[len..]);
    }
    expanded.push_str(remaining);
    Ok(expanded)
}

pub fn outline(text: &str) -> Vec<(usize, &str)> {
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let trimmed = line.trim();
            let first = trimmed.split_whitespace().next()?.to_ascii_uppercase();
            matches!(
                first.as_str(),
                "CREATE" | "PROCEDURE" | "FUNCTION" | "CURSOR" | "TYPE"
            )
            .then_some((index + 1, trimmed))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn substitutes_explicit_defines_without_recursive_expansion() {
        let defines = BTreeMap::from([("OWNER".into(), "SCOTT".into()), ("X".into(), "&X".into())]);
        assert_eq!(
            substitute("&owner..EMP &&x", &defines).as_deref(),
            Ok("SCOTT.EMP &X")
        );
        assert!(substitute("&missing", &defines).is_err());
    }
}
