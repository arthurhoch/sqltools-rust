mod sources;

use std::ops::Range;

use crate::{
    oracle::{Identifier, ObjectName},
    script::{self, TokenKind},
};

use sources::QuerySources;

pub(super) struct ColumnSource {
    pub names: Vec<String>,
    pub catalog: Option<ObjectName>,
}

pub(super) fn name_at(source: &str, byte: usize) -> Option<ObjectName> {
    let tokens = nearby_tokens(source, byte)?;
    let index = token_at(&tokens, byte)?;
    let start = reference_start(&tokens, index)?;
    let (name, end) = qualified_name(&tokens, start)?;
    if tokens.get(end).is_some_and(|token| token.value == "@") {
        return None;
    }
    if !tokens.get(end).is_some_and(|token| token.value == ".") {
        let sources = QuerySources::new(&tokens);
        let target = match &name.owner {
            Some(alias) => sources.find(start, alias),
            None => sources.declared_alias(start),
        };
        if let Some(columns) = target {
            return columns.catalog;
        }
        if index >= end {
            return None;
        }
    }
    Some(name)
}

pub(super) fn completion_source(source: &str, byte: usize) -> Option<ColumnSource> {
    let tokens = nearby_tokens(source, byte)?;
    let index = token_at(&tokens, byte)?;
    let dot = if tokens[index].value == "." && tokens[index].bytes.end <= byte {
        index
    } else if matches!(tokens[index].kind, TokenKind::Identifier | TokenKind::Word) {
        index
            .checked_sub(1)
            .filter(|&prior| tokens[prior].value == ".")?
    } else {
        return None;
    };
    let qualifier = dot.checked_sub(1)?;
    let start = reference_start(&tokens, qualifier)?;
    let (name, end) = qualified_name(&tokens[..dot], start)?;
    if end != dot {
        return None;
    }
    if name.owner.is_none()
        && let Some(target) = QuerySources::new(&tokens).find(qualifier, &name.name)
    {
        return Some(target);
    }
    Some(ColumnSource {
        names: Vec::new(),
        catalog: Some(name),
    })
}

struct Lexeme<'a> {
    value: &'a str,
    kind: TokenKind,
    bytes: Range<usize>,
    scope: Option<usize>,
    close: Option<usize>,
}

impl Lexeme<'_> {
    fn word(&self, value: &str) -> bool {
        self.kind == TokenKind::Word && self.value.eq_ignore_ascii_case(value)
    }

    fn identifier(&self) -> Option<Identifier> {
        let text = match self.kind {
            TokenKind::Identifier => self
                .value
                .strip_prefix('"')?
                .strip_suffix('"')?
                .replace("\"\"", "\""),
            TokenKind::Word if self.value.chars().next()?.is_alphabetic() => self.value.to_owned(),
            _ => return None,
        };
        Some(Identifier {
            text,
            quoted: self.kind == TokenKind::Identifier,
        })
    }
}

fn nearby_tokens(source: &str, byte: usize) -> Option<Vec<Lexeme<'_>>> {
    let statement = script::at_cursor(source, byte)?;
    if byte < statement.bytes.start || byte > statement.bytes.end {
        return None;
    }
    let mut open = Vec::<usize>::new();
    let mut tokens: Vec<Lexeme<'_>> = Vec::new();
    let text = statement.text(source);
    for token in script::tokens(text)
        .filter(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment))
    {
        let value = &text[token.bytes.clone()];
        if value == ")"
            && let Some(start) = open.pop()
        {
            let end = tokens.len();
            tokens[start].close = Some(end);
        }
        let scope = open.last().copied();
        if value == "(" {
            open.push(tokens.len());
        }
        tokens.push(Lexeme {
            value,
            kind: token.kind,
            bytes: statement.bytes.start + token.bytes.start
                ..statement.bytes.start + token.bytes.end,
            scope,
            close: None,
        });
    }
    Some(tokens)
}

fn token_at(tokens: &[Lexeme<'_>], byte: usize) -> Option<usize> {
    let index = tokens.partition_point(|token| token.bytes.end <= byte);
    // A selection ending immediately before a delimiter leaves the caret on that delimiter.
    if let Some(token) = tokens.get(index)
        && token.bytes.contains(&byte)
        && !matches!(token.value, "," | ")" | ";")
    {
        return Some(index);
    }
    index
        .checked_sub(1)
        .filter(|&previous| tokens[previous].bytes.end == byte)
}

fn reference_start(tokens: &[Lexeme<'_>], mut index: usize) -> Option<usize> {
    if tokens[index].value == "." {
        index = index.checked_sub(1)?;
    }
    tokens[index].identifier()?;
    while index >= 2 && tokens[index - 1].value == "." && tokens[index - 2].identifier().is_some() {
        index -= 2;
    }
    Some(index)
}

fn qualified_name(tokens: &[Lexeme<'_>], start: usize) -> Option<(ObjectName, usize)> {
    let first = tokens.get(start)?.identifier()?;
    if tokens.get(start + 1).is_some_and(|dot| dot.value == ".")
        && let Some(name) = tokens.get(start + 2).and_then(Lexeme::identifier)
    {
        return Some((
            ObjectName {
                owner: Some(first),
                name,
            },
            start + 3,
        ));
    }
    Some((
        ObjectName {
            owner: None,
            name: first,
        },
        start + 1,
    ))
}

pub(super) fn query_table(query: &str) -> Option<String> {
    let first = script::tokens(query)
        .find(|token| !matches!(token.kind, TokenKind::Comment | TokenKind::Whitespace))?;
    let tokens = nearby_tokens(query, first.bytes.start)?;
    if !tokens.first()?.word("SELECT") {
        return None;
    }
    let top_level = |token: &&Lexeme<'_>| token.scope.is_none();
    if tokens.iter().filter(top_level).any(|token| {
        ["UNION", "INTERSECT", "MINUS", "EXCEPT"]
            .iter()
            .any(|word| token.word(word))
    }) {
        return None;
    }
    let start = tokens
        .iter()
        .position(|token| token.scope.is_none() && token.word("FROM"))?
        + 1;
    let (_, mut end) = qualified_name(&tokens, start)?;
    let table: String = tokens[start..end].iter().map(|token| token.value).collect();
    if let Some(alias) = tokens.get(end)
        && !is_clause_word(alias)
        && alias.identifier().is_some()
    {
        end += 1;
    }
    if let Some(next) = tokens.get(end)
        && next.value != ";"
        && ![
            "WHERE", "GROUP", "ORDER", "HAVING", "CONNECT", "START", "FETCH", "OFFSET", "FOR",
        ]
        .iter()
        .any(|word| next.word(word))
    {
        return None;
    }
    Some(table)
}

pub(super) fn qualified_table(source: &str) -> bool {
    let source = source.trim();
    let Some(tokens) = nearby_tokens(source, source.len()) else {
        return false;
    };
    qualified_name(&tokens, 0).is_some_and(|(_, end)| {
        end == tokens.len()
            && tokens.first().is_some_and(|token| token.bytes.start == 0)
            && tokens
                .last()
                .is_some_and(|token| token.bytes.end == source.len())
            && script::tokens(source).all(|token| token.kind != TokenKind::Comment)
    })
}

fn source_word(token: &Lexeme<'_>) -> bool {
    ["FROM", "JOIN", "UPDATE", "INTO", "USING"]
        .into_iter()
        .any(|word| token.word(word))
}

fn same_identifier(left: &Identifier, right: &Identifier) -> bool {
    match (left.quoted, right.quoted) {
        (true, true) => left.text == right.text,
        (false, false) => left.text.eq_ignore_ascii_case(&right.text),
        (true, false) => left.text == right.text.to_uppercase(),
        (false, true) => left.text.to_uppercase() == right.text,
    }
}

fn is_clause_word(token: &Lexeme<'_>) -> bool {
    source_word(token)
        || [
            "WHERE",
            "ON",
            "GROUP",
            "ORDER",
            "HAVING",
            "RETURNING",
            "SET",
            "CONNECT",
            "START",
            "FETCH",
            "FOR",
            "OFFSET",
            "INNER",
            "OUTER",
            "LEFT",
            "RIGHT",
            "FULL",
            "CROSS",
            "NATURAL",
            "UNION",
            "INTERSECT",
            "MINUS",
            "EXCEPT",
            "VALUES",
            "WHEN",
            "MODEL",
            "PIVOT",
            "UNPIVOT",
            "USING",
            "PARTITION",
            "SUBPARTITION",
            "AS",
        ]
        .into_iter()
        .any(|word| token.word(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_defaults_to_a_single_named_query_source() {
        assert_eq!(
            query_table("-- note\nselect emp.id from \"HR Team\".employees emp where exists (select 1 from t);").as_deref(),
            Some("\"HR Team\".employees")
        );
        for query in [
            "select * from first, second",
            "select * from first f join second s on f.id = s.id",
            "select * from employees@remote",
            "select * from employees union all select * from contractors",
            "with c as (select * from employees) select * from c",
            "select * from (select * from employees)",
        ] {
            assert_eq!(query_table(query), None, "{query}");
        }
        assert!(qualified_table("  \"HR Team\".\"MixedCase\"  "));
        assert!(!qualified_table("HR.EMP; drop table HR.SALARY"));
        assert!(!qualified_table("HR/* comment */.EMP"));
    }

    #[test]
    fn similar_table_names_do_not_reuse_a_previous_find_object_target() {
        let source = "select * from hr.emp_role;\nselect * from hr.emp;";
        for name in ["emp_role", "emp"] {
            let cursor = source.rfind(name).unwrap() + 1;
            let object = name_at(source, cursor).unwrap();
            assert_eq!(object.owner.unwrap().text, "hr");
            assert_eq!(object.name.text, name);
        }
    }

    #[test]
    fn bare_column_does_not_inherit_a_matching_table_alias() {
        let sql = "select dept, dept.id from hr.employees dept";
        let bare = name_at(sql, sql.find("dept,").unwrap()).unwrap();
        assert!(bare.owner.is_none());
        assert_eq!(bare.name.text, "dept");
        for cursor in [sql.find(".id").unwrap() + 1, sql.rfind("dept").unwrap()] {
            let table = name_at(sql, cursor).unwrap();
            assert_eq!(table.owner.unwrap().text, "hr");
            assert_eq!(table.name.text, "employees");
        }
    }

    #[test]
    fn lookup_and_completion_use_the_word_touching_the_left_of_a_delimiter() {
        let sql = "select t.id, max(t.amount) from hr.orders t";
        for delimiter in [',', ')'] {
            let byte = sql.find(delimiter).unwrap();
            let table = name_at(sql, byte).unwrap();
            assert_eq!(table.name.text, "orders");
            let columns = completion_source(sql, byte).unwrap().catalog.unwrap();
            assert_eq!(columns.name.text, "orders");
            assert_eq!(columns.owner.unwrap().text, "hr");
        }
        let sql = "select t.id  , t.amount from hr.orders t";
        assert!(name_at(sql, sql.find(',').unwrap()).is_none());
    }

    #[test]
    fn schema_in_a_from_list_is_not_an_alias_even_after_a_comma() {
        let sql = "select hr.id, o.id from people hr, /* schema */ hr.orders o";
        let schema = sql.find("hr.orders").unwrap();
        for cursor in [schema, schema + 4] {
            let table = name_at(sql, cursor).unwrap();
            assert_eq!(table.name.text, "orders");
            assert_eq!(table.owner.unwrap().text, "hr");
        }
        let completion = completion_source(sql, schema + 3).unwrap().catalog.unwrap();
        assert_eq!(completion.name.text, "hr");
        let alias = name_at(sql, sql.find("hr.id").unwrap()).unwrap();
        assert_eq!(alias.name.text, "people");
    }

    #[test]
    fn aliases_and_quoted_names_resolve_to_the_correct_catalog_input() {
        let text = "select b.column_name from \"HR Owner\".\"A\"\"B\" b";
        let name = name_at(text, text.find("column_name").unwrap()).unwrap();
        assert!(
            name.owner
                .is_some_and(|owner| owner.quoted && owner.text == "HR Owner")
        );
        assert!(name.name.quoted);
        assert_eq!(name.name.text, "A\"B");

        let text = "select a. from catalog_table a";
        let end = text.find("a.").unwrap() + 2;
        let qualifier = completion_source(text, end).unwrap().catalog.unwrap();
        assert_eq!(qualifier.name.text, "catalog_table");
    }

    #[test]
    fn nested_scopes_do_not_leak_sibling_aliases_or_names_inside_literals() {
        let text = "select q.id, (select q.ref from inner_tab q where q.code = q'[q.id]') from outer_tab q";
        assert_eq!(
            name_at(text, text.find("q.id").unwrap()).unwrap().name.text,
            "outer_tab"
        );
        assert_eq!(
            name_at(text, text.find("q.ref").unwrap())
                .unwrap()
                .name
                .text,
            "inner_tab"
        );
        let quoted = text.rfind("q.id").unwrap();
        assert!(name_at(text, quoted).is_none());
        let text = "select global_schema.orders.id from global_schema.orders";
        let name = name_at(text, text.find(".id").unwrap() + 1).unwrap();
        assert!(
            name.owner
                .is_some_and(|owner| owner.text == "global_schema")
        );
        assert_eq!(name.name.text, "orders");
    }

    #[test]
    fn resolves_comma_sources_and_wildcards_through_nested_queries_and_ctes() {
        let text = "select d. from emp e, (select d1.* from hr.dept d1) d";
        let source = completion_source(text, text.find("d.").unwrap() + 2).unwrap();
        let target = source.catalog.unwrap();
        assert_eq!(target.owner.unwrap().text, "hr");
        assert_eq!(target.name.text, "dept");

        let text = "with e1 as (select * from emp), e2 as (select * from e1), e3 as (select * from e2) select e. from e3 e";
        let target = completion_source(text, text.find("e.").unwrap() + 2)
            .unwrap()
            .catalog
            .unwrap();
        assert_eq!(target.name.text, "emp");

        let text = "select e. from remote_emp@sydney.example.com e";
        let source = completion_source(text, text.find("e.").unwrap() + 2).unwrap();
        assert!(source.catalog.is_none() && source.names.is_empty());
    }

    #[test]
    fn completes_projected_names_offline_without_leaking_other_union_branches() {
        let text = "with names (employee_num, \"Job Title\") as (select empno, job from emp) select e. from names e";
        let source = completion_source(text, text.find("e.").unwrap() + 2).unwrap();
        assert_eq!(source.names, ["EMPLOYEE_NUM", "Job Title"]);
        assert!(source.catalog.is_none());
        let text = "select e. from (select d.id, 'x' as \"Text Display\", sum(d.count) total from dept d) e";
        let source = completion_source(text, text.find("e.").unwrap() + 2).unwrap();
        assert_eq!(source.names, ["ID", "Text Display", "TOTAL"]);
        assert!(source.catalog.is_none());
        let text = "select e. from emp e union select e. from dept e";
        let source = completion_source(text, text.rfind("e.").unwrap() + 2).unwrap();
        assert_eq!(source.catalog.unwrap().name.text, "dept");
    }
}
