use std::ops::Range;

use super::{
    FormatOptions, Gap, Lexeme, TokenKind, comma_items, inline_width, outer_tokens, space_between,
};

pub(super) struct ProjectionLayout {
    rows: Vec<usize>,
    alias_columns: Vec<(usize, usize, bool)>,
    alias_width: usize,
    item_count: usize,
    brick_rows: Option<Vec<usize>>,
    explicit_aliases: bool,
}

impl ProjectionLayout {
    pub(super) fn new(
        tokens: &[Lexeme<'_>],
        start: usize,
        depth: usize,
        options: FormatOptions,
        linked: Option<&Self>,
    ) -> Self {
        let end = projection_end(tokens, start);
        let items = projected_items(tokens, start..end);
        let item_count = items.len();
        let has_comments = tokens[start..end].iter().any(|token| token.comment());
        let alias_columns: Vec<_> = items
            .iter()
            .filter_map(|range| {
                let offset = alias_start(&tokens[range.clone()])?;
                let alias = range.start + offset;
                Some((
                    alias,
                    alias_expression_width(&tokens[range.start..alias]),
                    tokens[alias].word("AS"),
                ))
            })
            .collect();
        let mut alias_width = alias_columns
            .iter()
            .map(|&(_, width, _)| width)
            .max()
            .unwrap_or_default();
        if !alias_columns.is_empty() && !has_comments {
            let widest_unaliased = items
                .iter()
                .enumerate()
                .filter(|(_, item)| alias_start(&tokens[(*item).clone()]).is_none())
                .map(|(index, item)| {
                    inline_width(&tokens[item.clone()]) + usize::from(index + 1 < item_count)
                })
                .max()
                .unwrap_or_default();
            alias_width = alias_width.max(widest_unaliased.saturating_sub(1));
        }
        let bricks = items.len() >= 5 && !has_comments && options.brick_lists;
        let mut brick_rows = None;
        let rows = if !bricks {
            items.iter().map(|item| item.start).collect()
        } else if let Some(previous) = linked
            .filter(|layout| layout.item_count == item_count)
            .and_then(|layout| layout.brick_rows.as_ref())
        {
            brick_rows = Some(previous.clone());
            previous.iter().map(|&index| items[index].start).collect()
        } else {
            let indent_width = usize::from(options.indent_width.clamp(1, 32));
            let line_width = usize::from(options.line_width)
                .saturating_sub((depth + 1) * indent_width)
                .max(16);
            let max_items = usize::from(options.items_per_row.max(1));
            let mut width = 0;
            let mut count = 0;
            let mut rows = Vec::new();
            let mut indices = Vec::new();
            for (index, item) in items.into_iter().enumerate() {
                let expression = &tokens[item.clone()];
                let function_spaces = outer_tokens(expression)
                    .filter_map(|index| {
                        index.checked_sub(1).map(|start| &expression[start..=index])
                    })
                    .filter(|pair| {
                        brick_function_gap(pair[0], pair[1]) && !space_between(pair[0], pair[1])
                    })
                    .count();
                let length = inline_width(expression) + function_spaces + 2;
                if count == 0 || count == max_items || width + length - 1 > line_width {
                    rows.push(item.start);
                    indices.push(index);
                    count = 0;
                    width = 0;
                }
                width += length;
                count += 1;
            }
            brick_rows = Some(indices);
            rows
        };
        let alias_columns = if bricks { Vec::new() } else { alias_columns };
        let explicit_aliases = alias_columns.iter().any(|&(_, _, explicit)| explicit);
        Self {
            rows,
            alias_columns,
            alias_width,
            item_count,
            brick_rows,
            explicit_aliases,
        }
    }

    pub(super) fn place(&self, tokens: &[Lexeme<'_>], index: usize) -> Gap {
        if self.rows.binary_search(&index).is_ok() {
            Gap::Line
        } else if let Ok(alias) = self
            .alias_columns
            .binary_search_by_key(&index, |&(index, _, _)| index)
        {
            let (_, width, explicit) = self.alias_columns[alias];
            let align_name = if self.explicit_aliases && !explicit {
                3
            } else {
                0
            };
            Gap::Pad(self.alias_width - width + 1 + align_name)
        } else if self.brick_rows.is_some()
            && index > 0
            && brick_function_gap(tokens[index - 1], tokens[index])
        {
            Gap::Pad(1)
        } else {
            Gap::Inline
        }
    }
}

fn brick_function_gap(previous: Lexeme<'_>, token: Lexeme<'_>) -> bool {
    token.text == "(" && matches!(previous.kind, TokenKind::Word | TokenKind::Identifier)
}

fn alias_expression_width(tokens: &[Lexeme<'_>]) -> usize {
    if !tokens.iter().any(|token| token.comment()) {
        return inline_width(tokens);
    }
    let mut longest_line = 0;
    let mut line_width = 0;
    let mut previous = None;
    for &token in tokens {
        if token.leading.contains('\n') {
            longest_line = longest_line.max(line_width);
            line_width = 0;
            previous = None;
        }
        if !token.comment() {
            line_width += token.text.chars().count()
                + usize::from(previous.is_some_and(|previous| space_between(previous, token)));
            previous = Some(token);
        }
    }
    longest_line.max(line_width)
}

fn projection_end(tokens: &[Lexeme<'_>], start: usize) -> usize {
    outer_tokens(&tokens[start..])
        .map(|index| start + index)
        .find(|&index| {
            tokens[index].any_word(&["FROM", "INTO", "UNION", "INTERSECT", "MINUS"])
                || matches!(tokens[index].text, ")" | ";")
        })
        .unwrap_or(tokens.len())
}

pub(super) fn projected_items(tokens: &[Lexeme<'_>], range: Range<usize>) -> Vec<Range<usize>> {
    comma_items(tokens, range)
        .into_iter()
        .filter_map(|range| {
            let item = &tokens[range.clone()];
            let first = item.iter().position(|token| !token.comment())?;
            let last = item.iter().rposition(|token| !token.comment())?;
            Some(range.start + first..range.start + last + 1)
        })
        .collect()
}

pub(super) fn unquoted_aliases(tokens: &[Lexeme<'_>], start: usize) -> Vec<usize> {
    let end = projection_end(tokens, start);
    projected_items(tokens, start..end)
        .into_iter()
        .filter_map(|range| {
            let item = &tokens[range.clone()];
            let alias = alias_start(item)?;
            let name = alias + usize::from(item[alias].word("AS"));
            item.get(name)
                .is_some_and(|token| token.kind == TokenKind::Word)
                .then_some(range.start + name)
        })
        .collect()
}

pub(super) fn alias_start(item: &[Lexeme<'_>]) -> Option<usize> {
    if let Some(index) = outer_tokens(item).find(|&index| item[index].word("AS")) {
        return Some(index);
    }
    let [.., previous, alias] = item else {
        return None;
    };
    if item.len() == 2 && previous.any_word(&["DISTINCT", "ALL", "UNIQUE"]) {
        return None;
    }
    let supported_name = alias.kind == TokenKind::Identifier
        || alias.kind == TokenKind::Word
            && alias
                .text
                .as_bytes()
                .first()
                .is_some_and(|byte| byte.is_ascii_alphabetic())
            && !super::super::is_keyword(alias.text);
    let after_expression = matches!(
        previous.kind,
        TokenKind::Word | TokenKind::Literal | TokenKind::Identifier | TokenKind::Bind
    ) || previous.text == ")";
    (supported_name && after_expression && !alias.leading.is_empty()).then_some(item.len() - 1)
}
