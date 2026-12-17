use std::ops::Range;

use super::{
    ColumnSource, Identifier, Lexeme, ObjectName, is_clause_word, qualified_name, same_identifier,
    source_word,
};

const MAX_QUERY_DEPTH: usize = 32;

pub(super) struct QuerySources<'a, 'sql> {
    tokens: &'a [Lexeme<'sql>],
}

struct Source {
    index: usize,
    alias_index: Option<usize>,
    alias: Identifier,
    target: Target,
}

enum Target {
    Named(ObjectName),
    Query(usize),
    Remote,
}

impl<'a, 'sql> QuerySources<'a, 'sql> {
    pub(super) fn new(tokens: &'a [Lexeme<'sql>]) -> Self {
        Self { tokens }
    }

    pub(super) fn find(&self, index: usize, qualifier: &Identifier) -> Option<ColumnSource> {
        self.find_source(index, qualifier)
            .map(|source| self.columns(source, 0))
    }

    // A bare word can be a column with the same spelling as a table alias.
    // Follow it only at the alias declaration itself.
    pub(super) fn declared_alias(&self, index: usize) -> Option<ColumnSource> {
        let scope = self.tokens[index].scope;
        self.sources(scope, self.branch(scope, index))
            .into_iter()
            .find(|source| source.alias_index == Some(index))
            .map(|source| self.columns(source, 0))
    }

    fn find_source(&self, reference: usize, qualifier: &Identifier) -> Option<Source> {
        let mut index = reference;
        loop {
            let scope = self.tokens[index].scope;
            let branch = self.branch(scope, index);
            let sources = self.sources(scope, branch);
            // In FROM a hr, hr.orders o the second "hr" names a schema.
            if sources.iter().any(|source| source.index == reference) {
                return None;
            }
            if let Some(source) = sources
                .into_iter()
                .find(|source| same_identifier(&source.alias, qualifier))
            {
                return Some(source);
            }
            index = scope?;
        }
    }

    fn branch(&self, scope: Option<usize>, index: usize) -> Range<usize> {
        let mut bounds = self.bounds(scope);
        for (position, token) in self
            .tokens
            .iter()
            .enumerate()
            .take(bounds.end)
            .skip(bounds.start)
        {
            if token.scope != scope || !query_separator(token) {
                continue;
            }
            if position < index {
                bounds.start = position + 1;
            } else {
                bounds.end = position;
                break;
            }
        }
        bounds
    }

    fn bounds(&self, scope: Option<usize>) -> Range<usize> {
        scope.map_or(0..self.tokens.len(), |open| {
            open + 1..self.tokens[open].close.unwrap_or(self.tokens.len())
        })
    }

    fn sources(&self, scope: Option<usize>, branch: Range<usize>) -> Vec<Source> {
        let mut sources = Vec::new();
        let mut in_from = false;
        for index in branch.clone() {
            let token = &self.tokens[index];
            if token.scope != scope {
                continue;
            }
            if from_terminator(token) {
                in_from = false;
            } else if source_word(token) || (in_from && token.value == ",") {
                in_from |= token.word("FROM") || token.word("JOIN");
                if let Some(source) = self.source_at(index + 1, branch.end, scope) {
                    sources.push(source);
                }
            }
        }
        sources
    }

    fn source_at(&self, index: usize, limit: usize, scope: Option<usize>) -> Option<Source> {
        let tokens = self.tokens.get(..limit)?;
        let first = tokens.get(index)?;
        if is_clause_word(first) {
            return None;
        }
        let (target, mut end, fallback) = if first.value == "(" {
            let close = first.close?;
            self.first_select(index)?;
            (Target::Query(index), close + 1, None)
        } else {
            let (name, mut end) = qualified_name(tokens, index)?;
            let fallback = name.name.clone();
            let target = if tokens.get(end).is_some_and(|token| token.value == "@") {
                let (_, link_end) = qualified_name(tokens, end + 1)?;
                end = link_end;
                while tokens.get(end).is_some_and(|token| token.value == ".")
                    && tokens.get(end + 1).and_then(Lexeme::identifier).is_some()
                {
                    end += 2;
                }
                Target::Remote
            } else {
                Target::Named(name)
            };
            (target, end, Some(fallback))
        };
        if tokens
            .get(end)
            .is_some_and(|token| token.word("PARTITION") || token.word("SUBPARTITION"))
            && let Some(close) = tokens.get(end + 1).and_then(|token| token.close)
        {
            end = close + 1;
        }
        if tokens.get(end).is_some_and(|token| token.word("AS")) {
            end += 1;
        }
        let alias = tokens
            .get(end)
            .filter(|token| token.scope == scope && !is_clause_word(token))
            .and_then(Lexeme::identifier);
        Some(Source {
            index,
            alias_index: alias.as_ref().map(|_| end),
            alias: alias.or(fallback)?,
            target,
        })
    }

    fn columns(&self, source: Source, depth: usize) -> ColumnSource {
        let mut result = ColumnSource {
            names: Vec::new(),
            catalog: None,
        };
        if depth >= MAX_QUERY_DEPTH {
            return result;
        }
        match source.target {
            Target::Remote => {}
            Target::Query(open) => return self.projection(open, depth + 1),
            Target::Named(name) => {
                if name.owner.is_none()
                    && let Some((open, explicit)) =
                        self.common_table_expression(source.index, &name.name)
                {
                    if let Some(names) = explicit {
                        result.names = names;
                    } else {
                        return self.projection(open, depth + 1);
                    }
                } else {
                    result.catalog = Some(name);
                }
            }
        }
        result
    }

    fn projection(&self, open: usize, depth: usize) -> ColumnSource {
        let mut result = ColumnSource {
            names: Vec::new(),
            catalog: None,
        };
        let Some(select) = self.first_select(open) else {
            return result;
        };
        let scope = Some(open);
        let branch = self.branch(scope, select);
        let mut start = select + 1;
        if let Some(token) = self.tokens.get(start)
            && ["DISTINCT", "ALL", "UNIQUE"]
                .into_iter()
                .any(|word| token.word(word))
        {
            start += 1;
        }
        let projection_items = start..=branch.end;
        for end in projection_items {
            let separator = self.tokens.get(end).filter(|token| token.scope == scope);
            let finished = end == branch.end || separator.is_some_and(|token| token.word("FROM"));
            if !finished && separator.is_none_or(|token| token.value != ",") {
                continue;
            }
            let item = &self.tokens[start..end];
            if let Some(name) = projection_name(item, scope) {
                result.names.push(catalog_name(name));
            } else if let Some(qualifier) = wildcard(item) {
                let mut sources = self.sources(scope, branch.clone()).into_iter();
                let source = match qualifier {
                    Some(alias) => sources.find(|source| same_identifier(&source.alias, &alias)),
                    None => sources.next().filter(|_| sources.next().is_none()),
                };
                if let Some(source) = source {
                    let columns = self.columns(source, depth);
                    result.names.extend(columns.names);
                    if result.catalog.is_none() {
                        result.catalog = columns.catalog;
                    }
                }
            }
            if finished {
                break;
            }
            start = end + 1;
        }
        result
    }

    fn first_select(&self, open: usize) -> Option<usize> {
        self.bounds(Some(open)).find(|&index| {
            self.tokens[index].scope == Some(open) && self.tokens[index].word("SELECT")
        })
    }

    fn common_table_expression(
        &self,
        mut index: usize,
        name: &Identifier,
    ) -> Option<(usize, Option<Vec<String>>)> {
        loop {
            let scope = self.tokens[index].scope;
            if let Some(with) = (self.bounds(scope).start..index)
                .rev()
                .map_while(|position| {
                    let token = &self.tokens[position];
                    (token.scope != scope || token.value != ";").then_some(position)
                })
                .find(|&position| {
                    self.tokens[position].scope == scope && self.tokens[position].word("WITH")
                })
                && let Some(target) = self.cte_after(with + 1, index, name)
            {
                return Some(target);
            }
            index = scope?;
        }
    }

    fn cte_after(
        &self,
        mut index: usize,
        before: usize,
        name: &Identifier,
    ) -> Option<(usize, Option<Vec<String>>)> {
        while index < before {
            let candidate = self.tokens.get(index)?.identifier()?;
            index += 1;
            let mut names = None;
            if self.tokens.get(index)?.value == "(" {
                let close = self.tokens.get(index)?.close?;
                names = Some(
                    self.tokens[index + 1..close]
                        .iter()
                        .filter_map(Lexeme::identifier)
                        .map(catalog_name)
                        .collect(),
                );
                index = close + 1;
            }
            if !self.tokens.get(index)?.word("AS") {
                return None;
            }
            let open = index + 1;
            let close = self.tokens.get(open)?.close?;
            if same_identifier(&candidate, name) {
                return Some((open, names));
            }
            if self.tokens.get(close + 1)?.value != "," {
                return None;
            }
            index = close + 2;
        }
        None
    }
}

fn query_separator(token: &Lexeme<'_>) -> bool {
    token.value == ";"
        || ["UNION", "INTERSECT", "MINUS", "EXCEPT"]
            .into_iter()
            .any(|word| token.word(word))
}

fn from_terminator(token: &Lexeme<'_>) -> bool {
    [
        "WHERE",
        "GROUP",
        "ORDER",
        "HAVING",
        "CONNECT",
        "START",
        "FETCH",
        "OFFSET",
        "SET",
        "VALUES",
        "RETURNING",
        "WHEN",
        "MODEL",
    ]
    .into_iter()
    .any(|word| token.word(word))
}

fn projection_name(item: &[Lexeme<'_>], scope: Option<usize>) -> Option<Identifier> {
    let last = item.last().filter(|token| token.scope == scope)?;
    let name = last.identifier()?;
    if item.len() == 1
        || (!item.len().is_multiple_of(2)
            && item.chunks(2).all(|parts| {
                parts[0].identifier().is_some() && parts.get(1).is_none_or(|dot| dot.value == ".")
            }))
    {
        return Some(name);
    }
    let before = &item[item.len() - 2];
    let can_end_expression = before.identifier().is_some()
        || before.value == ")"
        || matches!(
            before.kind,
            crate::script::TokenKind::Literal | crate::script::TokenKind::Bind
        )
        || before
            .value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_digit);
    (last.bytes.start > before.bytes.end
        && can_end_expression
        && !is_clause_word(last)
        && !["END", "NULL", "THEN", "ELSE"]
            .into_iter()
            .any(|word| last.word(word)))
    .then_some(name)
}

fn wildcard(item: &[Lexeme<'_>]) -> Option<Option<Identifier>> {
    match item {
        [star] if star.value == "*" => Some(None),
        [alias, dot, star] if dot.value == "." && star.value == "*" => {
            Some(Some(alias.identifier()?))
        }
        _ => None,
    }
}

fn catalog_name(name: Identifier) -> String {
    if name.quoted {
        name.text
    } else {
        name.text.to_uppercase()
    }
}
