use super::{
    FormatOptions, Gap, Lexeme, TokenKind, Writer,
    brick::LinkedInsert,
    delete::{DeleteLayout, Returning},
    inline_width,
    projection::ProjectionLayout,
    update,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Query,
    Insert,
    Update,
    Delete,
    Merge,
}

fn kind(token: Lexeme<'_>) -> Option<Kind> {
    if token.any_word(&["SELECT", "WITH"]) {
        Some(Kind::Query)
    } else if token.word("INSERT") {
        Some(Kind::Insert)
    } else if token.word("UPDATE") {
        Some(Kind::Update)
    } else if token.word("DELETE") {
        Some(Kind::Delete)
    } else if token.word("MERGE") {
        Some(Kind::Merge)
    } else {
        None
    }
}

pub(super) fn starts_dml(token: Lexeme<'_>) -> bool {
    kind(token).is_some()
}

pub(super) fn format(
    tokens: &[Lexeme<'_>],
    eol: &'static str,
    base: usize,
    options: FormatOptions,
) -> Option<String> {
    let mut writer = Writer::new(eol, base, options);
    emit(tokens, &mut writer, 0, Gap::Inline)?;
    Some(writer.finish())
}

pub(super) fn emit<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    level: usize,
    first_gap: Gap,
) -> Option<()> {
    let command = tokens
        .iter()
        .find(|token| !token.comment())
        .and_then(|token| kind(*token))?;
    let options = writer.options;
    let linked = if command == Kind::Merge && options.linked_merge_lists {
        LinkedInsert::in_merge(tokens, options)
    } else {
        None
    };
    let update = if command == Kind::Update {
        update::UpdateLayout::new(tokens)
    } else {
        None
    };
    let merge_update = if command == Kind::Merge {
        update::UpdateLayout::in_merge(tokens)
    } else {
        None
    };
    let merge_returning = if command == Kind::Merge {
        Returning::for_merge(tokens, options)
    } else {
        None
    };
    let delete = (command == Kind::Delete).then(|| DeleteLayout::new(tokens));
    let output_start = writer.output.len();
    let mut queries = vec![Query::new(command, 0)];
    let mut parentheses = 0_usize;
    for (index, &token) in tokens.iter().enumerate() {
        let mut depth = level + queries.last()?.indent;
        let mut gap = if index == 0 { first_gap } else { Gap::KeepLine };
        let mut lowercase_alias = false;
        let previous = index.checked_sub(1).map(|previous| tokens[previous]);

        let nested = queries.len() > 1;
        let query = queries.last_mut()?;
        let inline_query = query.inline;
        if token.text == ")" && query.parentheses == parentheses && nested {
            depth = level + query.closing_indent;
            queries.pop();
            gap = if inline_query { Gap::Inline } else { Gap::Line };
        } else if query.parentheses == parentheses && !token.comment() {
            let (placement, extra_depth) = query.place(tokens, index, previous, options);
            lowercase_alias = options.lowercase_aliases && query.is_alias(token);
            depth += extra_depth;
            if index != 0 {
                gap = placement;
            }
        }
        if inline_query {
            gap = Gap::Inline;
        }
        if !nested && let Some(update) = &update {
            (gap, depth) = update.placement(tokens, index, level, gap, depth, options);
        }
        if !nested && let Some(delete) = &delete {
            (gap, depth) = delete.placement(tokens, index, level, gap, depth);
        }
        if !nested && command == Kind::Merge {
            if let Some(layout) = merge_update
                .as_ref()
                .filter(|layout| layout.covers_set(index))
            {
                (gap, depth) = layout.placement(tokens, index, level + 1, gap, depth, options);
            } else if let Some((position, indent)) = merge_returning
                .as_ref()
                .and_then(|shape| shape.place(index))
            {
                gap = if matches!(position, Gap::Line) {
                    Gap::OneLine
                } else {
                    position
                };
                depth = level + indent;
            } else if token.word("LOG") {
                gap = Gap::OneLine;
                depth = level + 1;
            } else if token.word("REJECT") {
                gap = Gap::Line;
                depth = level + 2;
            } else if token.text == "(" && previous.is_some_and(|previous| previous.word("USING")) {
                gap = Gap::Pad(0);
            } else if token.text == ";"
                || token.text == "(" && previous.is_some_and(|previous| previous.word("INSERT"))
            {
                gap = Gap::Inline;
            }
        }
        if let Some((placement, linked_level)) =
            linked.as_ref().and_then(|linked| linked.placement(index))
        {
            gap = placement;
            depth = level + linked_level;
        } else if token.text == "||"
            && tokens.get(index + 1).is_some_and(|operand| {
                let width = operand
                    .text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .count();
                writer.column() + width + 4 > usize::from(options.line_width.max(16))
                    || token.leading.contains('\n')
            })
        {
            gap = Gap::Line;
            depth += 1;
        }
        if lowercase_alias {
            writer.push_spelling(token, depth, gap, &token.text.to_ascii_lowercase());
        } else {
            writer.push(token, depth, gap);
        }

        match token.text {
            "(" => {
                parentheses += 1;
                let next = tokens[index + 1..]
                    .iter()
                    .copied()
                    .find(|item| !item.comment());
                if next.is_some_and(|item| item.any_word(&["SELECT", "WITH"])) {
                    let mut child = Query::new(Kind::Query, parentheses);
                    let parent_indent = queries.last()?.indent;
                    let dml_indent = if nested {
                        None
                    } else if command == Kind::Merge {
                        Some(1)
                    } else {
                        update
                            .as_ref()
                            .and_then(|layout| layout.subquery_level(index))
                            .or_else(|| {
                                delete
                                    .as_ref()
                                    .and_then(|layout| layout.subquery_level(index))
                            })
                    };
                    child.closing_indent = dml_indent.unwrap_or(parent_indent);
                    child.indent = child.closing_indent + 1;
                    child.inline = inline_query
                        || !nested
                            && (update.is_some() || delete.is_some())
                            && short_query(&tokens[index + 1..]);
                    child.merge_projection = command == Kind::Merge;
                    queries.push(child);
                }
            }
            ")" => parentheses = parentheses.checked_sub(1)?,
            _ => {}
        }
    }
    if parentheses != 0 {
        return None;
    }
    if update.is_some() || delete.is_some() {
        update::align_comments(&mut writer.output, output_start);
    }
    Some(())
}

fn short_query(tokens: &[Lexeme<'_>]) -> bool {
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().copied().enumerate() {
        if token.comment() {
            return false;
        }
        match token.text {
            "(" => depth += 1,
            ")" if depth == 0 => return inline_width(&tokens[..index]) <= 60,
            ")" => depth -= 1,
            _ => {}
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clause {
    Start,
    Projection,
    From,
    Join,
    Predicate,
    MergeBranch,
    Other,
}

struct Query {
    kind: Kind,
    parentheses: usize,
    clause: Clause,
    case_depth: usize,
    multiline_projection: bool,
    inline_hint: bool,
    between: bool,
    seen_select: bool,
    alias_expected: bool,
    indent: usize,
    closing_indent: usize,
    inline: bool,
    wrap_projection_at: Option<usize>,
    merge_predicate: bool,
    merge_projection: bool,
    projection_layout: Option<ProjectionLayout>,
}

impl Query {
    fn new(kind: Kind, parentheses: usize) -> Self {
        Self {
            kind,
            parentheses,
            clause: Clause::Start,
            case_depth: 0,
            multiline_projection: false,
            inline_hint: false,
            between: false,
            seen_select: false,
            alias_expected: false,
            indent: 0,
            closing_indent: 0,
            inline: false,
            wrap_projection_at: Some(40),
            merge_predicate: false,
            merge_projection: false,
            projection_layout: None,
        }
    }

    fn is_alias(&mut self, token: Lexeme<'_>) -> bool {
        let previous_was_as = std::mem::take(&mut self.alias_expected);
        if self.clause == Clause::Projection && self.case_depth == 0 {
            self.alias_expected = token.word("AS");
            return previous_was_as && token.kind == TokenKind::Word;
        }
        false
    }

    fn place(
        &mut self,
        tokens: &[Lexeme<'_>],
        index: usize,
        previous: Option<Lexeme<'_>>,
        options: FormatOptions,
    ) -> (Gap, usize) {
        let token = tokens[index];
        if token.word("CASE") {
            self.case_depth += 1;
        } else if token.word("END") {
            self.case_depth = self.case_depth.saturating_sub(1);
        }
        if self.case_depth > 0 {
            return (
                Gap::KeepLine,
                usize::from(self.multiline_projection && self.clause == Clause::Projection),
            );
        }

        if token.word("SELECT") {
            self.clause = Clause::Projection;
            self.seen_select = true;
            self.inline_hint = tokens
                .get(index + 1)
                .is_some_and(|token| token.text.starts_with("/*+"));
            self.multiline_projection = vertical_projection(
                &tokens[index + 1..],
                if self.merge_projection {
                    u8::MAX
                } else {
                    options.items_per_row
                },
                self.wrap_projection_at,
            );
            self.projection_layout = (self.merge_projection && self.multiline_projection)
                .then(|| ProjectionLayout::new(tokens, index + 1, self.indent, options));
            return (Gap::Line, 0);
        }
        if token.word("WITH") && self.clause == Clause::Start {
            return (Gap::Line, 0);
        }
        if token.word("FROM") && (self.kind != Kind::Delete || self.clause != Clause::Start) {
            self.clause = Clause::From;
            return (
                if self.inline_hint {
                    Gap::Inline
                } else {
                    Gap::Line
                },
                0,
            );
        }
        if starts_join(tokens, index, previous) {
            self.clause = Clause::Join;
            return (Gap::Line, 0);
        }
        if token.word("ON") && self.clause == Clause::Join {
            self.clause = Clause::Predicate;
            return (Gap::Line, 1);
        }
        if token.word("WHERE") || token.word("HAVING") || token.any_word(&["CONNECT", "START"]) {
            if self.kind == Kind::Merge && self.clause == Clause::MergeBranch {
                self.merge_predicate = true;
                return (Gap::Line, 2);
            }
            self.clause = Clause::Predicate;
            self.between = false;
            return (Gap::Line, 0);
        }
        if self.clause == Clause::Predicate {
            if token.word("BETWEEN") {
                self.between = true;
            } else if token.word("AND") && self.between {
                self.between = false;
            } else if token.any_word(&["AND", "OR"]) {
                return (Gap::Line, 1);
            }
        }
        if token.any_word(&[
            "GROUP",
            "ORDER",
            "UNION",
            "INTERSECT",
            "MINUS",
            "FETCH",
            "OFFSET",
            "RETURNING",
        ]) {
            self.clause = Clause::Other;
            return (Gap::Line, 0);
        }
        if self.kind == Kind::Merge {
            if token.any_word(&["USING", "ON", "WHEN"]) {
                if token.word("WHEN") {
                    self.clause = Clause::MergeBranch;
                    self.merge_predicate = false;
                }
                return (Gap::Line, 1);
            }
            if self.clause == Clause::MergeBranch {
                if self.merge_predicate && token.any_word(&["AND", "OR"]) {
                    return (Gap::Line, 3);
                }
                if self.merge_predicate
                    && previous.is_some_and(|previous| previous.any_word(&["AND", "OR"]))
                {
                    return (Gap::Inline, 3);
                }
                if token.any_word(&["UPDATE", "DELETE", "INSERT", "SET"]) {
                    return (Gap::Line, 2);
                }
                if token.word("VALUES") {
                    return (Gap::Line, 3);
                }
                return (Gap::KeepLine, 2);
            }
        }
        if token.word("SET") && self.kind == Kind::Update
            || token.word("VALUES") && self.kind == Kind::Insert
        {
            self.clause = Clause::Other;
            return (Gap::Line, 0);
        }
        if self.clause == Clause::Projection {
            let after_hint = previous.is_some_and(|previous| previous.text.starts_with("--+"));
            if options.keep_first_projection_inline
                && previous.is_some_and(|previous| previous.word("SELECT"))
            {
                return (Gap::Inline, 0);
            }
            if let Some(layout) = &self.projection_layout {
                return (layout.place(index), 1);
            }
            if self.multiline_projection
                && previous.is_some_and(|previous| previous.text == "," || previous.word("SELECT"))
            {
                return (Gap::Line, 1);
            }
            return (
                Gap::Inline,
                usize::from(after_hint || self.multiline_projection),
            );
        }
        if token.word("AS") && self.kind == Kind::Query && !self.seen_select {
            return (Gap::Inline, 0);
        }
        (Gap::KeepLine, 0)
    }
}

fn starts_join(tokens: &[Lexeme<'_>], index: usize, previous: Option<Lexeme<'_>>) -> bool {
    let token = tokens[index];
    let qualifier = |token: Lexeme<'_>| {
        token.any_word(&[
            "LEFT", "RIGHT", "FULL", "INNER", "OUTER", "CROSS", "NATURAL",
        ])
    };
    if previous.is_some_and(qualifier) {
        return false;
    }
    token.word("JOIN")
        || qualifier(token)
            && tokens[index + 1..]
                .iter()
                .copied()
                .find(|token| !token.comment() && !qualifier(*token))
                .is_some_and(|token| token.word("JOIN"))
}

fn vertical_projection(tokens: &[Lexeme<'_>], items_per_row: u8, width: Option<usize>) -> bool {
    let mut depth = 0_usize;
    let mut commas = 0;
    let mut broken = false;
    let mut end = tokens.len();
    for (index, token) in tokens.iter().copied().enumerate() {
        if depth == 0 {
            if token.word("FROM") || matches!(token.text, ";" | ")") {
                end = index;
                break;
            }
            commas += usize::from(token.text == ",");
            broken |= token.leading.contains('\n') && !token.comment();
        }
        match token.text {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    commas >= usize::from(items_per_row.max(1))
        || commas > 0 && broken
        || width.is_some_and(|maximum| inline_width(&tokens[..end]) > maximum)
}
