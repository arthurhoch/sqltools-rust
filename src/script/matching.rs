use std::ops::Range;

use super::{Command, TokenKind, at_cursor, is_create_modifier, statements, tokens};

pub(crate) struct SyntaxMatch {
    pub target: usize,
    pub selection: Range<usize>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Structure {
    Unit,
    Block,
    If,
    Loop,
    Case,
    Delimiter(char),
}

struct Scope {
    kind: Structure,
    opening: Range<usize>,
    steps: Vec<Range<usize>>,
    declaration: bool,
}

impl Scope {
    fn new(kind: Structure, opening: Range<usize>) -> Self {
        Self {
            kind,
            opening,
            steps: Vec::new(),
            declaration: false,
        }
    }

    fn declaration(kind: Structure, opening: Range<usize>) -> Self {
        Self {
            declaration: true,
            ..Self::new(kind, opening)
        }
    }

    fn finish(&self, closing: Range<usize>, cursor: &mut Search) {
        use std::iter::once;

        let markers = once(&self.opening)
            .chain(self.steps.iter())
            .chain(once(&closing));
        let end_index = self.steps.len() + 1;
        for (index, current) in markers.clone().enumerate() {
            let rank = if current.contains(&cursor.byte) {
                0
            } else if current.end == cursor.byte {
                1
            } else {
                continue;
            };
            if let Some(partner) =
                markers
                    .clone()
                    .nth(if index == end_index { 0 } else { index + 1 })
            {
                cursor.offer(rank, current, partner);
            }
        }
        if cursor.search_interior && self.opening.end <= cursor.byte && cursor.byte < closing.start
        {
            cursor.offer(2, &self.opening, &closing);
        }
    }
}

struct Search {
    byte: usize,
    search_interior: bool,
    best: Option<((u8, usize), SyntaxMatch)>,
}

impl Search {
    fn offer(&mut self, rank: u8, current: &Range<usize>, partner: &Range<usize>) {
        let span = current.start.min(partner.start)..current.end.max(partner.end);
        let score = (rank, span.len());
        if self
            .best
            .as_ref()
            .is_none_or(|(previous, _)| score < *previous)
        {
            self.best = Some((
                score,
                SyntaxMatch {
                    target: partner.start,
                    selection: span,
                },
            ));
        }
    }
}

struct Lexeme<'a> {
    kind: TokenKind,
    value: &'a str,
    bytes: Range<usize>,
}

impl Lexeme<'_> {
    fn word(&self, value: &str) -> bool {
        self.kind == TokenKind::Word && self.value.eq_ignore_ascii_case(value)
    }
}

pub(crate) fn matching_token(source: &str, byte: usize) -> Option<SyntaxMatch> {
    let region = at_cursor(source, byte)?.bytes;
    if byte < region.start || byte > region.end {
        return None;
    }
    let mut search = Search {
        byte,
        search_interior: true,
        best: None,
    };
    let syntax = lexemes(source, region, |token| {
        if token.bytes.contains(&byte)
            && matches!(
                token.kind,
                TokenKind::Comment | TokenKind::Identifier | TokenKind::Literal
            )
        {
            search.search_interior = false;
        }
    });
    scan_scopes(&syntax, |scope, closing| scope.finish(closing, &mut search));
    search.best.map(|(_, found)| found)
}

pub(crate) fn folding_ranges(source: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    for statement in statements(source).filter(|statement| statement.command == Command::Sql) {
        let text = statement.text(source);
        if !text.contains('\n') {
            continue;
        }
        let syntax = lexemes(source, statement.bytes.clone(), |_| {});
        scan_scopes(&syntax, |scope, end| {
            ranges.push(scope.opening.start..end.end);
        });
        ranges.push(statement.bytes);
    }
    ranges
}

fn lexemes(
    source: &str,
    region: Range<usize>,
    mut visit: impl FnMut(&Lexeme<'_>),
) -> Vec<Lexeme<'_>> {
    let text = &source[region.clone()];
    tokens(text)
        .filter_map(|token| {
            let value = &text[token.bytes.clone()];
            let bytes = region.start + token.bytes.start..region.start + token.bytes.end;
            let lexeme = Lexeme {
                kind: token.kind,
                value,
                bytes,
            };
            visit(&lexeme);
            (!matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment)).then_some(lexeme)
        })
        .collect()
}

fn scan_scopes(syntax: &[Lexeme<'_>], mut finish: impl FnMut(Scope, Range<usize>)) {
    let mut blocks = Vec::<Scope>::new();
    let mut braces = Vec::<Scope>::new();
    let root_unit = root_unit(syntax);
    let mut index = 0;
    while let Some(token) = syntax.get(index) {
        if token.kind == TokenKind::Symbol {
            match token.value {
                "(" | "[" | "{" => {
                    let closing = match token.value {
                        "(" => ')',
                        "[" => ']',
                        _ => '}',
                    };
                    braces.push(Scope::new(
                        Structure::Delimiter(closing),
                        token.bytes.clone(),
                    ));
                }
                ")" | "]" | "}" => {
                    if let Some(scope) = braces.pop() {
                        if matches!(scope.kind, Structure::Delimiter(expected) if token.value.starts_with(expected))
                        {
                            finish(scope, token.bytes.clone());
                        } else {
                            braces.clear();
                        }
                    }
                }
                _ => {}
            }
        } else if root_unit == Some(index)
            || ((token.word("PROCEDURE") || token.word("FUNCTION"))
                && blocks.last().is_some_and(|scope| scope.declaration)
                && routine_has_body(&syntax[index + 1..]))
        {
            blocks.push(Scope::declaration(Structure::Unit, token.bytes.clone()));
        } else if token.word("DECLARE") {
            blocks.push(Scope::declaration(Structure::Block, token.bytes.clone()));
        } else if token.word("BEGIN") {
            if let Some(scope) = blocks.last_mut().filter(|scope| scope.declaration) {
                scope.steps.push(token.bytes.clone());
                scope.declaration = false;
            } else {
                blocks.push(Scope::new(Structure::Block, token.bytes.clone()));
            }
        } else if token.word("CASE") {
            blocks.push(Scope::new(Structure::Case, token.bytes.clone()));
        } else if token.word("IF") && !blocks.is_empty() {
            blocks.push(Scope::new(Structure::If, token.bytes.clone()));
        } else if token.word("LOOP") && !blocks.is_empty() {
            blocks.push(Scope::new(Structure::Loop, token.bytes.clone()));
        } else if token.word("END") {
            let qualifier = syntax.get(index + 1).and_then(|next| {
                [
                    ("IF", Structure::If),
                    ("LOOP", Structure::Loop),
                    ("CASE", Structure::Case),
                ]
                .into_iter()
                .find_map(|(word, kind)| next.word(word).then_some((kind, next)))
            });
            let expected = |scope: &Scope| match qualifier {
                Some((kind, _)) => scope.kind == kind,
                None => matches!(
                    scope.kind,
                    Structure::Case | Structure::Block | Structure::Unit
                ),
            };
            if blocks.last().is_some_and(expected)
                && let Some(scope) = blocks.pop()
            {
                let end = qualifier.map_or(token.bytes.end, |(_, end)| end.bytes.end);
                finish(scope, token.bytes.start..end);
            }
            index += usize::from(qualifier.is_some());
        } else if let Some(scope) = blocks.last_mut() {
            let branch = match scope.kind {
                Structure::If => token.word("ELSIF") || token.word("ELSE"),
                Structure::Case => token.word("WHEN") || token.word("ELSE"),
                Structure::Block | Structure::Unit => token.word("EXCEPTION"),
                _ => false,
            };
            if branch {
                scope.steps.push(token.bytes.clone());
            }
        }
        index += 1;
    }
}

fn root_unit(tokens: &[Lexeme<'_>]) -> Option<usize> {
    if !tokens.first().is_some_and(|token| token.word("CREATE")) {
        return None;
    }
    let (index, token) = tokens
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, token)| !is_create_modifier(token.value))?;
    ["PACKAGE", "TYPE", "PROCEDURE", "FUNCTION", "TRIGGER"]
        .into_iter()
        .any(|word| token.word(word))
        .then_some(index)
}

fn routine_has_body(tokens: &[Lexeme<'_>]) -> bool {
    let mut parentheses = 0_usize;
    for (index, token) in tokens.iter().enumerate() {
        match token.value {
            "(" => parentheses += 1,
            ")" => parentheses = parentheses.saturating_sub(1),
            ";" if parentheses == 0 => return false,
            _ if parentheses == 0 && (token.word("IS") || token.word("AS")) => {
                return tokens
                    .get(index + 1)
                    .is_some_and(|next| !next.word("LANGUAGE") && !next.word("EXTERNAL"));
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiters_skip_quoted_and_commented_text_and_match_in_both_directions() {
        let text = "select outer_fn(inner_fn(q'[α) }]'), /* ) ] */ :\"(Case)\") from dual";
        let open = text.find("outer_fn(").unwrap() + "outer_fn".len();
        let close = text.rfind(')').unwrap();
        let found = matching_token(text, open).unwrap();
        assert_eq!(found.target, close);
        assert_eq!(found.selection, open..close + 1);
        assert_eq!(matching_token(text, close + 1).unwrap().target, open);
        assert!(matching_token(text, text.find("α").unwrap()).is_none());
        assert!(matching_token("select ([)] from dual", 7).is_none());
    }

    #[test]
    fn plsql_branches_cycle_and_nested_case_does_not_consume_the_outer_end() {
        let text = "BEGIN IF n = 1 THEN x := CASE WHEN y = 1 THEN 2 ELSE 3 END; ELSIF n = 2 THEN NULL; ELSE NULL; END IF; END;\n/";
        let open = text.find("IF n").unwrap();
        let elsif = text.find("ELSIF").unwrap();
        let otherwise = text.rfind("ELSE").unwrap();
        let end = text.find("END IF").unwrap();
        assert_eq!(matching_token(text, open).unwrap().target, elsif);
        assert_eq!(matching_token(text, elsif).unwrap().target, otherwise);
        assert_eq!(matching_token(text, otherwise).unwrap().target, end);
        let reversed = matching_token(text, end + 4).unwrap();
        assert_eq!(reversed.target, open);
        assert_eq!(reversed.selection, open..end + "END IF".len());
    }

    #[test]
    fn package_navigation_distinguishes_local_routine_and_outer_unit() {
        let text = "CREATE OR REPLACE PACKAGE BODY demo AS PROCEDURE p IS BEGIN NULL; END p; BEGIN NULL; END demo;\n/\nselect 1 from dual;";
        let unit = text.find("PACKAGE").unwrap();
        let routine = text.find("PROCEDURE").unwrap();
        let first_begin = text.find("BEGIN").unwrap();
        let second_begin = text.rfind("BEGIN").unwrap();
        assert_eq!(matching_token(text, unit).unwrap().target, second_begin);
        assert_eq!(matching_token(text, routine).unwrap().target, first_begin);
        assert_eq!(
            matching_token(text, text.find("END p").unwrap())
                .unwrap()
                .target,
            routine
        );
        assert_eq!(
            matching_token(text, text.find("END demo").unwrap())
                .unwrap()
                .target,
            unit
        );
    }
}
