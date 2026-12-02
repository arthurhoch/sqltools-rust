use super::{
    FormatOptions, Gap, Lexeme, TokenKind, Writer,
    brick::LinkedInsert,
    case::CaseLayout,
    delete::{DeleteLayout, Returning},
    inline_width,
    insert::InsertLayout,
    leading_columns, outer_tokens,
    predicate::Predicates,
    projection::{ProjectionLayout, unquoted_aliases},
    space_between, update,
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
    let mut words = tokens.iter().copied().filter(|token| !token.comment());
    let first = words.next()?;
    let command = kind(first)?;
    if first.word("WITH")
        && words
            .next()
            .is_some_and(|token| token.any_word(&["FUNCTION", "PROCEDURE"]))
    {
        writer.verbatim(tokens, level, first_gap);
        return Some(());
    }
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
    let insert = (command == Kind::Insert).then(|| InsertLayout::new(tokens, options));
    let mut case_layout = (command == Kind::Query && tokens.iter().any(|token| token.word("CASE")))
        .then(|| CaseLayout::new(tokens));
    let mut predicates = Predicates::default();
    let output_start = writer.output.len();
    let mut multiline_scalar = false;
    let mut queries = vec![Query::new(command, 0)];
    queries[0].merge_projection = matches!(command, Kind::Insert | Kind::Query);
    let mut parentheses = 0_usize;
    for (index, &token) in tokens.iter().enumerate() {
        let mut depth = level + queries.last()?.indent;
        let mut gap = if index == 0 { first_gap } else { Gap::KeepLine };
        let mut lowercase_alias = false;
        let previous = index.checked_sub(1).map(|previous| tokens[previous]);

        let nested = queries.len() > 1;
        let query_depth = queries.len();
        let query = queries.last_mut()?;
        let inline_query = query.inline;
        let query_clause = query.clause;
        let projected_case_indent = (query.clause == Clause::Projection).then_some(depth + 1);
        if token.text == ")" && query.parentheses == parentheses && nested {
            depth = level + query.closing_indent;
            queries.pop();
            gap = if inline_query { Gap::Inline } else { Gap::Line };
        } else if query.parentheses == parentheses && !token.comment() {
            let (placement, extra_depth) = query.place(tokens, index, previous, options);
            lowercase_alias = query.aliases.binary_search(&index).is_ok();
            depth += extra_depth;
            if index != 0 {
                gap = placement;
            }
        } else if query.parentheses == parentheses && query.clause == Clause::Projection {
            if previous.is_some_and(|previous| previous.word("SELECT"))
                && (token.text.starts_with("--+") || token.text.starts_with("/*+"))
            {
                gap = Gap::Pad(1);
            } else {
                depth += 1;
                if token.text.starts_with("--")
                    && previous.is_some_and(|previous| previous.text == ",")
                {
                    gap = Gap::Inline;
                }
            }
        }
        if inline_query
            || !token.word("SELECT")
                && queries
                    .last()?
                    .compact_arm_end
                    .is_some_and(|end| index < end)
        {
            gap = Gap::Inline;
        }
        if !nested && let Some(update) = &update {
            (gap, depth) = update.placement(tokens, index, level, gap, depth, options);
        }
        if !nested && let Some(delete) = &delete {
            (gap, depth) = delete.placement(tokens, index, level, gap, depth);
        }
        if !nested && let Some(insert) = &insert {
            (gap, depth) = insert.place(index, gap, depth);
            if insert.compact_select.is_some_and(|select| index > select) {
                gap = Gap::Inline;
            }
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
        if let Some(layout) = &mut case_layout {
            (gap, depth) = layout.place(tokens, index, (gap, depth), projected_case_indent);
        }
        if command == Kind::Query {
            let predicate_indent = previous.and_then(|previous| {
                if query_clause == Clause::Predicate
                    && previous.any_word(&["WHERE", "AND", "OR", "HAVING", "ON"])
                {
                    Some(depth + 1)
                } else if previous.word("WHEN") {
                    Some(depth)
                } else {
                    None
                }
            });
            (gap, depth) = predicates.place(
                tokens,
                index,
                (query_depth, parentheses),
                predicate_indent,
                (gap, depth),
            );
            if matches!(gap, Gap::Inline | Gap::KeepLine) && needs_arithmetic_space(tokens, index) {
                gap = Gap::Pad(1);
            }
        }
        if let Some((placement, linked_level)) =
            linked.as_ref().and_then(|linked| linked.placement(index))
        {
            gap = placement;
            depth = level + linked_level;
        } else if token.text == "||"
            && tokens
                .get(index + 1)
                .is_some_and(|&operand| writer.concat_needs_line(token, operand))
        {
            gap = Gap::Line;
            depth += 1;
        }
        if lowercase_alias {
            writer.push_spelling(token, depth, gap, &token.text.to_ascii_lowercase());
        } else if let Some(comment) = reindent_block_comment(writer, token, depth, gap) {
            writer.push_spelling(token, depth, gap, &comment);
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
                            .or_else(|| {
                                insert.as_ref().and_then(|layout| {
                                    previous
                                        .and_then(|previous| layout.subquery_level(index, previous))
                                })
                            })
                    };
                    let lateral = previous.is_some_and(|previous| previous.word("LATERAL"))
                        || command == Kind::Query
                            && (query_clause == Clause::Predicate
                                || query_clause == Clause::From
                                    && previous.is_some_and(|previous| previous.word("FROM"))
                                || query_clause == Clause::Projection
                                    && previous.is_some_and(|previous| {
                                        previous.word("SELECT") || previous.text.starts_with("--+")
                                    }));
                    child.closing_indent =
                        dml_indent.unwrap_or(parent_indent + usize::from(lateral));
                    child.indent = child.closing_indent + 1;
                    child.inline = inline_query
                        || (!nested && (update.is_some() || delete.is_some())
                            || options.compact_selects
                                && command == Kind::Query
                                && !previous.is_some_and(|previous| previous.word("LATERAL")))
                            && short_query(&tokens[index + 1..]);
                    multiline_scalar |= command == Kind::Query
                        && !nested
                        && query_clause == Clause::Projection
                        && !child.inline;
                    child.merge_projection =
                        matches!(command, Kind::Merge | Kind::Insert | Kind::Query);
                    if command == Kind::Insert {
                        child.wrap_projection_at = Some(60);
                    }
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
    if case_layout.is_some() || multiline_scalar {
        super::case::align_projected_aliases(&mut writer.output, output_start);
    }
    if update.is_some()
        || delete.is_some()
        || command == Kind::Query && tokens.iter().any(|token| token.comment())
    {
        update::align_comments(&mut writer.output, output_start);
    }
    Some(())
}

fn reindent_block_comment(
    writer: &Writer<'_>,
    token: Lexeme<'_>,
    depth: usize,
    gap: Gap,
) -> Option<String> {
    if !token.text.starts_with("/*")
        || token.text.starts_with("/*+")
        || !matches!(gap, Gap::KeepLine | Gap::Line | Gap::OneLine)
    {
        return None;
    }
    let (first, rest) = token.text.split_once('\n')?;
    let (_, previous_indent) = token.leading.rsplit_once('\n')?;
    let previous_indent = leading_columns(previous_indent);
    let indent = writer.base + depth * usize::from(writer.options.indent_width.clamp(1, 32));
    if indent == previous_indent {
        return None;
    }
    let mut comment = String::with_capacity(token.text.len());
    comment.push_str(first);
    comment.push('\n');
    for line in rest.split_inclusive('\n') {
        let body = line.trim_start_matches([' ', '\t']);
        let prefix = &line[..line.len() - body.len()];
        let column = leading_columns(prefix)
            .saturating_add(indent)
            .saturating_sub(previous_indent);
        comment.extend(std::iter::repeat_n(' ', column));
        comment.push_str(body);
    }
    Some(comment)
}

fn needs_arithmetic_space(tokens: &[Lexeme<'_>], index: usize) -> bool {
    let around = if matches!(tokens[index].text, "+" | "-") {
        index
            .checked_sub(1)
            .and_then(|start| tokens.get(start..start + 3))
    } else {
        index
            .checked_sub(2)
            .and_then(|start| tokens.get(start..start + 3))
    };
    around.is_some_and(|pair| {
        let digit_word = |token: Lexeme<'_>| {
            token.kind == TokenKind::Word && token.text.bytes().all(|byte| byte.is_ascii_digit())
        };
        matches!(pair[1].text, "+" | "-")
            && (digit_word(pair[0]) || pair[0].kind == TokenKind::Bind)
            && digit_word(pair[2])
    })
}

pub(super) fn short_query(tokens: &[Lexeme<'_>]) -> bool {
    let mut depth = 0_usize;
    let mut width = 0;
    let mut previous = None;
    for &token in tokens {
        if token.comment() || token.text.contains('\n') {
            return false;
        }
        match token.text {
            "(" => depth += 1,
            ")" if depth == 0 => return true,
            ")" => depth -= 1,
            _ => {}
        }
        width += token.text.chars().count()
            + usize::from(previous.is_some_and(|previous| space_between(previous, token)));
        if width > 60 {
            return false;
        }
        previous = Some(token);
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clause {
    Start,
    Projection,
    Into,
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
    aliases: Vec<usize>,
    indent: usize,
    closing_indent: usize,
    inline: bool,
    wrap_projection_at: Option<usize>,
    merge_predicate: bool,
    merge_projection: bool,
    projection_layout: Option<ProjectionLayout>,
    set_operation: bool,
    compact_arm_end: Option<usize>,
    has_cte: bool,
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
            aliases: Vec::new(),
            indent: 0,
            closing_indent: 0,
            inline: false,
            wrap_projection_at: Some(40),
            merge_predicate: false,
            merge_projection: false,
            projection_layout: None,
            set_operation: false,
            compact_arm_end: None,
            has_cte: false,
        }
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
            if options.lowercase_aliases {
                self.aliases = unquoted_aliases(tokens, index + 1);
            }
            self.inline_hint = tokens
                .get(index + 1)
                .is_some_and(|token| token.text.starts_with("/*+"));
            // A compact first arm leaves room for a wider linked projection.
            let projection_limit =
                if self.set_operation && !self.multiline_projection && options.compact_selects {
                    let indent = self.indent * usize::from(options.indent_width.clamp(1, 32));
                    Some(usize::from(options.line_width).saturating_sub(indent + "SELECT ".len()))
                } else {
                    self.wrap_projection_at
                };
            self.multiline_projection = vertical_projection(
                &tokens[index + 1..],
                if self.merge_projection {
                    u8::MAX
                } else {
                    options.items_per_row
                },
                projection_limit,
            );
            self.projection_layout =
                (self.merge_projection && self.multiline_projection).then(|| {
                    let linked = if self.set_operation {
                        self.projection_layout.as_ref()
                    } else {
                        None
                    };
                    ProjectionLayout::new(tokens, index + 1, self.indent, options, linked)
                });
            self.set_operation = false;
            self.compact_arm_end = if options.compact_selects && self.kind == Kind::Query {
                compact_arm(tokens, index, self.has_cte)
            } else {
                None
            };
            return (Gap::Line, 0);
        }
        if token.word("INTO") && self.kind == Kind::Query && self.clause == Clause::Projection {
            self.clause = Clause::Into;
            let values = &tokens[index + 1..];
            let end = outer_tokens(values)
                .find(|&index| values[index].word("FROM") || values[index].text == ";")
                .unwrap_or(values.len());
            let values = &values[..end];
            self.multiline_projection =
                inline_width(values) > 60 || values.iter().any(|token| token.comment());
            self.projection_layout = self.multiline_projection.then(|| {
                ProjectionLayout::new(
                    tokens,
                    index + 1,
                    self.indent,
                    options,
                    self.projection_layout.as_ref(),
                )
            });
            return (Gap::Line, 0);
        }
        if token.word("WITH") && self.clause == Clause::Start {
            self.has_cte = true;
            return (Gap::Line, 0);
        }
        if token.word("FROM") && (self.kind != Kind::Delete || self.clause != Clause::Start) {
            self.clause = Clause::From;
            return (
                if self.inline_hint && !self.multiline_projection {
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
                return (Gap::Inline, 0);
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
            if token.any_word(&["UNION", "INTERSECT", "MINUS"]) {
                self.set_operation = true;
            }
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
                return (layout.place(tokens, index), 1);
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
        if self.clause == Clause::From
            && token.word("LATERAL")
            && previous.is_some_and(|previous| previous.text == ",")
        {
            return (Gap::Line, 1);
        }
        if self.clause == Clause::Into {
            return self
                .projection_layout
                .as_ref()
                .map_or((Gap::Inline, 0), |layout| (layout.place(tokens, index), 1));
        }
        if token.word("AS") && self.kind == Kind::Query && !self.seen_select {
            return (Gap::Inline, 0);
        }
        if token.text == "("
            && self.kind == Kind::Query
            && self.clause == Clause::Start
            && previous
                .is_some_and(|previous| previous.kind == TokenKind::Word && !previous.word("AS"))
        {
            return (Gap::Pad(0), 0);
        }
        if matches!(token.text, "." | "..")
            && previous.is_some_and(|previous| previous.word("FROM"))
        {
            return (Gap::Pad(1), 0);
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
            if token.any_word(&["FROM", "INTO"]) || matches!(token.text, ";" | ")") {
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

fn compact_arm(tokens: &[Lexeme<'_>], start: usize, has_cte: bool) -> Option<usize> {
    let end = outer_tokens(&tokens[start..])
        .skip(1)
        .map(|index| start + index)
        .find(|&index| {
            tokens[index].any_word(&["UNION", "INTERSECT", "MINUS", "INTO"])
                || matches!(tokens[index].text, ")" | ";")
        })
        .unwrap_or(tokens.len());
    let arm = &tokens[start..end];
    (!arm.iter().any(|token| {
        token.comment()
            || token.text.contains('\n')
            || token.word("JOIN")
            || has_cte && token.any_word(&["ORDER", "GROUP"])
            || !has_cte && token.word("WHERE")
    }) && inline_width(arm) <= 60)
        .then_some(end)
}
