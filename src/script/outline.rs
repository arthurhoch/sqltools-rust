use std::{iter::Peekable, ops::Range};

use super::{
    Command, Statement, Terminator, TokenKind, alternative_quote, is_create_modifier, quoted_end,
    significant_tokens, statements, terminator, tokens,
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OutlineItem {
    pub line: usize,
    pub bytes: Range<usize>,
    pub depth: usize,
    pub label: String,
}

pub(crate) fn outline_is_complete(source: &str) -> bool {
    let mut end = 0;
    for statement in statements(source) {
        if !comments_are_closed(&source[end..statement.bytes.start])
            || statement.command == Command::Sql
                && !outline_statement_complete(statement.text(source))
        {
            return false;
        }
        end = statement.bytes.end;
    }
    comments_are_closed(&source[end..])
}

fn comments_are_closed(source: &str) -> bool {
    tokens(source).all(|token| {
        token.kind != TokenKind::Comment
            || !matches!(source[token.bytes].strip_prefix("/*"), Some(comment) if !comment.ends_with("*/"))
    })
}

fn delimiters_are_closed(source: &str) -> bool {
    let mut parentheses = 0_usize;
    for token in tokens(source) {
        let text = &source[token.bytes];
        match token.kind {
            TokenKind::Symbol if text == "(" => parentheses += 1,
            TokenKind::Symbol if text == ")" => {
                let Some(depth) = parentheses.checked_sub(1) else {
                    return false;
                };
                parentheses = depth;
            }
            TokenKind::Comment if text.starts_with("/*") && !text[2..].ends_with("*/") => {
                return false;
            }
            TokenKind::Literal if !literal_is_closed(text) => return false,
            TokenKind::Identifier if quoted_end(text, '"').is_none() => return false,
            TokenKind::Bind if text.starts_with(":\"") && quoted_end(&text[1..], '"').is_none() => {
                return false;
            }
            _ => {}
        }
    }
    parentheses == 0
}

fn literal_is_closed(text: &str) -> bool {
    if let Some((prefix, closing)) = alternative_quote(text) {
        text[prefix..]
            .strip_suffix('\'')
            .is_some_and(|body| body.ends_with(closing))
    } else {
        quoted_end(text.trim_start_matches(['n', 'N']), '\'').is_some()
    }
}

fn outline_statement_complete(text: &str) -> bool {
    if !delimiters_are_closed(text) {
        return false;
    }
    let mut words = significant_tokens(text);
    let Some(first) = words.next() else {
        return true;
    };
    if !matches!(terminator(first, &text[first.len()..]), Terminator::PlSql) {
        return true;
    }
    let mut tail = ["", "", first];
    let mut has_begin = first.eq_ignore_ascii_case("BEGIN");
    let mut call_spec = false;
    for word in words {
        has_begin |= word.eq_ignore_ascii_case("BEGIN");
        call_spec |= word.eq_ignore_ascii_case("LANGUAGE")
            && ["AS", "IS"]
                .iter()
                .any(|keyword| tail[2].eq_ignore_ascii_case(keyword))
            || first.eq_ignore_ascii_case("CREATE") && word.eq_ignore_ascii_case("CALL");
        tail = [tail[1], tail[2], word];
    }
    let [before_name, name, end] = tail;
    end == ";"
        && (name.eq_ignore_ascii_case("END")
            || before_name.eq_ignore_ascii_case("END")
                && !["CASE", "IF", "LOOP"]
                    .iter()
                    .any(|keyword| name.eq_ignore_ascii_case(keyword))
            || call_spec && !has_begin)
}

pub(crate) fn outline_items(source: &str) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    for statement in statements(source).filter(|statement| statement.command == Command::Sql) {
        let mut header = outline_tokens(source, &statement).peekable();
        let Some(first) = header.next().filter(|token| token.kind == TokenKind::Word) else {
            continue;
        };
        let keyword = first.text.to_ascii_uppercase();
        match keyword.as_str() {
            "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "CREATE" => {}
            _ => continue,
        }
        let unit = if keyword == "CREATE" {
            named_unit(&mut header)
        } else {
            None
        };
        let label = unit.as_ref().map_or_else(
            || statement_excerpt(statement.text(source)),
            |(kind, name)| format!("{kind} {name}"),
        );
        let tail = &source[statement.bytes.end..];
        let end = if tail.trim_start().starts_with(';') {
            statement.bytes.end + tail.len() - tail.trim_start().len() + 1
        } else {
            statement.bytes.end
        };
        items.push(OutlineItem {
            line: statement.line,
            bytes: statement.bytes.start..end,
            depth: 0,
            label,
        });
        if let Some((kind, _)) = unit {
            append_members(&mut header, &mut items, kind == "TYPE");
        }
    }
    items
}

fn statement_excerpt(source: &str) -> String {
    let first_line = source.lines().next().unwrap_or_default().trim();
    let mut excerpt: String = first_line.chars().take(120).collect();
    if excerpt.len() < first_line.len() {
        excerpt.push('…');
    }
    excerpt
}

struct OutlineToken<'a> {
    text: &'a str,
    kind: TokenKind,
    line: usize,
    bytes: Range<usize>,
}

impl OutlineToken<'_> {
    fn word(&self, word: &str) -> bool {
        self.kind == TokenKind::Word && self.text.eq_ignore_ascii_case(word)
    }
}

fn outline_tokens<'a>(
    source: &'a str,
    statement: &Statement,
) -> impl Iterator<Item = OutlineToken<'a>> {
    let text = statement.text(source);
    let start = statement.bytes.start;
    let mut line = statement.line;
    tokens(text).filter_map(move |token| {
        let text = &text[token.bytes.clone()];
        let token_line = line;
        line += text.bytes().filter(|&byte| byte == b'\n').count();
        (!matches!(token.kind, TokenKind::Comment | TokenKind::Whitespace)).then_some(
            OutlineToken {
                text,
                kind: token.kind,
                line: token_line,
                bytes: start + token.bytes.start..start + token.bytes.end,
            },
        )
    })
}

fn named_unit<'a>(
    tokens: &mut Peekable<impl Iterator<Item = OutlineToken<'a>>>,
) -> Option<(&'static str, String)> {
    let object = tokens.find(|token| !is_create_modifier(token.text))?;
    let kind = match object.text.to_ascii_uppercase().as_str() {
        "PACKAGE" if tokens.next_if(|token| token.word("BODY")).is_some() => "PACKAGE BODY",
        "TYPE" if tokens.next_if(|token| token.word("BODY")).is_some() => "TYPE BODY",
        "PACKAGE" => "PACKAGE",
        "TYPE" => "TYPE",
        "PROCEDURE" => "PROCEDURE",
        "FUNCTION" => "FUNCTION",
        "TRIGGER" => "TRIGGER",
        _ => return None,
    };

    if tokens.next_if(|token| token.word("IF")).is_some() {
        tokens.next_if(|token| token.word("NOT"))?;
        tokens.next_if(|token| token.word("EXISTS"))?;
    }
    let (name, _) = object_name(tokens)?;
    Some((kind, name))
}

fn object_name<'a>(
    tokens: &mut Peekable<impl Iterator<Item = OutlineToken<'a>>>,
) -> Option<(String, usize)> {
    let is_name =
        |token: &OutlineToken<'_>| matches!(token.kind, TokenKind::Word | TokenKind::Identifier);
    let first = tokens.next_if(is_name)?;
    if tokens.next_if(|token| token.text == ".").is_some() {
        let next = tokens.next_if(is_name)?;
        Some((format!("{}.{}", first.text, next.text), next.bytes.end))
    } else {
        Some((first.text.to_owned(), first.bytes.end))
    }
}

enum Scope {
    RoutineDeclaration(Option<usize>),
    AnonymousDeclaration,
    Executable(Option<usize>),
    Case,
}

fn append_members<'a>(
    tokens: &mut Peekable<impl Iterator<Item = OutlineToken<'a>>>,
    items: &mut Vec<OutlineItem>,
    type_specification: bool,
) {
    let mut scopes = Vec::new();
    let mut declaration_boundary = false;
    while let Some(token) = tokens.next() {
        if declaration_boundary && token.kind == TokenKind::Word {
            let keyword = token.text.to_ascii_uppercase();
            if matches!(
                keyword.as_str(),
                "PROCEDURE" | "FUNCTION" | "CURSOR" | "TYPE"
            ) && let Some((name, name_end)) = object_name(tokens)
            {
                let is_routine = matches!(keyword.as_str(), "PROCEDURE" | "FUNCTION");
                let (header_end, has_body) = if is_routine {
                    read_routine_header(tokens, name_end, type_specification)
                } else {
                    (name_end, false)
                };
                let visible = scopes
                    .iter()
                    .all(|scope| matches!(scope, Scope::RoutineDeclaration(_)));
                let item = visible.then(|| {
                    items.push(OutlineItem {
                        line: token.line,
                        bytes: token.bytes.start..header_end,
                        depth: scopes.len() + 1,
                        label: format!("{keyword} {name}"),
                    });
                    items.len() - 1
                });
                if has_body {
                    scopes.push(Scope::RoutineDeclaration(item));
                }
                declaration_boundary = is_routine;
                continue;
            }
        }

        if token.word("DECLARE") {
            scopes.push(Scope::AnonymousDeclaration);
        } else if token.word("BEGIN") {
            if let Some(scope) = scopes.last_mut() {
                match scope {
                    Scope::RoutineDeclaration(item) => *scope = Scope::Executable(*item),
                    Scope::AnonymousDeclaration => *scope = Scope::Executable(None),
                    _ => scopes.push(Scope::Executable(None)),
                }
            } else {
                scopes.push(Scope::Executable(None));
            }
        } else if token.word("CASE") {
            scopes.push(Scope::Case);
        } else if token.word("END")
            && tokens
                .next_if(|next| next.word("IF") || next.word("LOOP"))
                .is_none()
        {
            let end_case = tokens.next_if(|next| next.word("CASE"));
            if let Some(Scope::Executable(Some(index))) = scopes.pop()
                && end_case.is_none()
            {
                tokens.next_if(|next| matches!(next.kind, TokenKind::Word | TokenKind::Identifier));
                if let Some(semicolon) = tokens.next_if(|next| next.text == ";") {
                    items[index].bytes.end = semicolon.bytes.end;
                    declaration_boundary = true;
                    continue;
                }
            }
        }

        declaration_boundary = matches!(token.text, ";" | "(" | ",")
            || ["DECLARE", "IS", "AS", "MEMBER", "STATIC", "CONSTRUCTOR"]
                .iter()
                .any(|keyword| token.word(keyword));
    }
}

fn read_routine_header<'a>(
    tokens: &mut Peekable<impl Iterator<Item = OutlineToken<'a>>>,
    mut end: usize,
    type_specification: bool,
) -> (usize, bool) {
    let mut parentheses = 0_usize;
    while let Some(token) = tokens.next_if(|token| {
        !type_specification || parentheses != 0 || !matches!(token.text, "," | ")")
    }) {
        end = token.bytes.end;
        match token.text {
            "(" => parentheses += 1,
            ")" => parentheses = parentheses.saturating_sub(1),
            ";" if parentheses == 0 => break,
            _ if parentheses == 0
                && (token.word("IS") || token.word("AS"))
                && tokens
                    .peek()
                    .is_some_and(|next| !next.word("LANGUAGE") && !next.word("EXTERNAL")) =>
            {
                return (end, true);
            }
            _ => {}
        }
    }
    (end, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_incomplete_outline_structure_without_treating_script_commands_as_sql() {
        for text in [
            "select f(1 from dual;",
            "select 'unclosed''",
            "select nq'[unclosed'",
            "select :\"unclosed",
            "select 1 from dual; /* unterminated",
            "create package p as procedure a;",
            "begin if x then null; end if;",
        ] {
            assert!(!outline_is_complete(text), "{text}");
        }
        for text in [
            "",
            "prompt plain text (without a close\nselect q'!('!' as value from dual;",
            "select 'escaped '' quote', :\"bind name\" from dual;",
            "create package p as procedure a; end p;\n/",
            "create procedure p as language java name 'P.invoke()';\n/",
            "create trigger t after insert on test_table call proc();\n/",
        ] {
            assert!(outline_is_complete(text), "{text}");
        }
    }

    #[test]
    fn lists_top_level_dml_and_ignores_keywords_in_comments_and_q_quotes() {
        let source = concat!(
            "-- delete from ignored;\r\n",
            "/*\r\nmerge into ignored;\r\n*/\r\n",
            "select q'[\r\nprocedure fake; begin null; end;\r\n]' from dual;\r\n",
            "with c as (select 1 from dual) select * from c;\r\n",
            "insert into t values (1); update t set n = 2;\r\n",
            "delete from t;\r\n",
            "merge into t using dual on (t.n = 1) when matched then update set t.n = 2;",
        );
        let items = outline_items(source);
        let starts: Vec<_> = items
            .iter()
            .map(|item| {
                (
                    item.line,
                    source[item.bytes.clone()].split_whitespace().next(),
                )
            })
            .collect();
        assert_eq!(
            starts,
            [
                (5, Some("select")),
                (8, Some("with")),
                (9, Some("insert")),
                (9, Some("update")),
                (10, Some("delete")),
                (11, Some("merge")),
            ]
        );
        assert!(items.iter().all(|item| item.depth == 0));
    }

    #[test]
    fn distinguishes_package_and_type_specifications_from_bodies() {
        let source = concat!(
            "create or replace\nnoneditionable /* modifier */ package\n",
            "  \"Example Schema\".demo authid current_user as\n",
            "  procedure write_value(p_amount number default 1);\nend;\n/\n",
            "create or replace editionable package /* comment */ body demo as\n",
            "  procedure write_value(p_amount number) is begin null; end;\nend;\n/\n",
            "create type thing force as object (id number, member function detail return number);\n/\n",
            "create or replace editionable type body thing as\n",
            "  member function detail return number is begin return id; end;\nend;\n/\n",
        );
        let items = outline_items(source);
        let headings: Vec<_> = items
            .iter()
            .map(|item| (item.depth, item.label.as_str()))
            .collect();
        assert_eq!(
            headings,
            [
                (0, "PACKAGE \"Example Schema\".demo"),
                (1, "PROCEDURE write_value"),
                (0, "PACKAGE BODY demo"),
                (1, "PROCEDURE write_value"),
                (0, "TYPE thing"),
                (1, "FUNCTION detail"),
                (0, "TYPE BODY thing"),
                (1, "FUNCTION detail"),
            ]
        );
    }

    #[test]
    fn finds_each_object_type_method_without_selecting_adjacent_signatures() {
        let source = concat!(
            "create type inventory authid current_user as object (\n",
            "  units number,\n",
            "  member function cost(base number, tax number) return number,\n",
            "  member procedure replenish(amount number),\n",
            "  static function empty return inventory\n",
            ");\n/\n",
        );
        let members: Vec<_> = outline_items(source)
            .into_iter()
            .skip(1)
            .map(|item| (item.label, &source[item.bytes]))
            .collect();
        assert_eq!(
            members,
            [
                (
                    "FUNCTION cost".into(),
                    "function cost(base number, tax number) return number",
                ),
                (
                    "PROCEDURE replenish".into(),
                    "procedure replenish(amount number)",
                ),
                ("FUNCTION empty".into(), "function empty return inventory"),
            ]
        );
    }

    #[test]
    fn skips_anonymous_scopes_and_clears_for_an_empty_worksheet() {
        let source = concat!(
            "<<batch>>\ndeclare\n  procedure hidden is begin null; end;\n",
            "begin delete from t; end;\n/\n",
            "create package body p as\n",
            "  procedure visible as\n    procedure helper is begin null; end;\n",
            "  begin\n    declare\n      procedure hidden_inside is begin null; end;\n",
            "    begin hidden_inside; end;\n  end;\n",
            "  function other return number is begin return 1; end;\nend;\n/\n",
            "select 1 from dual;",
        );
        let items = outline_items(source);
        let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "PACKAGE BODY p",
                "PROCEDURE visible",
                "PROCEDURE helper",
                "FUNCTION other",
                "select 1 from dual",
            ]
        );
        assert_eq!(items[2].depth, 2);
        assert!(outline_items("").is_empty());
        assert!(outline_items("/* SELECT 1; */\n-- CREATE TYPE fake;").is_empty());
    }
}
