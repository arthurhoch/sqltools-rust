use std::ops::Range;

use super::{FormatOptions, Gap, Lexeme, comma_items, inline_width, outer_tokens};

const RETURNING_MAX_ITEMS: usize = 5;
const RETURNING_MAX_WIDTH: usize = 60;

pub(super) struct DeleteLayout {
    filter: Option<usize>,
    returning: Option<Returning>,
}

impl DeleteLayout {
    pub(super) fn new(tokens: &[Lexeme<'_>]) -> Self {
        let filter = outer_tokens(tokens).find(|&index| tokens[index].word("WHERE"));
        Self {
            filter,
            returning: Returning::new(tokens),
        }
    }

    pub(super) fn placement(
        &self,
        tokens: &[Lexeme<'_>],
        index: usize,
        level: usize,
        gap: Gap,
        depth: usize,
    ) -> (Gap, usize) {
        let token = tokens[index];
        if token.text == ";" {
            return (Gap::Inline, depth);
        }
        if let Some((gap, indent)) = self.returning.as_ref().and_then(|shape| shape.place(index)) {
            return (gap, level + indent);
        }
        if token.word("WITH") && tokens.get(index + 1).is_some_and(|item| item.word("READ")) {
            return (Gap::Line, level + 2);
        }
        if self.filter.is_some_and(|filter| index >= filter)
            || index > 0 && tokens[index - 1].text.starts_with("--")
        {
            return (gap, depth + 1);
        }
        (gap, depth)
    }

    pub(super) fn subquery_level(&self, opening: usize) -> Option<usize> {
        self.filter
            .is_some_and(|filter| opening > filter)
            .then_some(2)
    }
}

pub(super) struct Returning {
    first: usize,
    into: usize,
    end: usize,
    expressions: Rows,
    targets: Rows,
    compact: bool,
}

impl Returning {
    fn new(tokens: &[Lexeme<'_>]) -> Option<Self> {
        Self::with_profile(tokens, None)
    }

    pub(super) fn for_merge(tokens: &[Lexeme<'_>], options: FormatOptions) -> Option<Self> {
        Self::with_profile(tokens, Some(options))
    }

    pub(super) fn for_insert(tokens: &[Lexeme<'_>]) -> Option<Self> {
        Self::new(tokens)
    }

    fn with_profile(tokens: &[Lexeme<'_>], merge: Option<FormatOptions>) -> Option<Self> {
        let mut outer = outer_tokens(tokens);
        let first = outer.find(|&index| tokens[index].any_word(&["RETURNING", "RETURN"]))?;
        let into = outer.find(|&index| tokens[index].word("INTO"))?;
        let end = outer
            .find(|&index| tokens[index].text == ";" || tokens[index].word("LOG"))
            .unwrap_or(tokens.len());
        let (expressions, targets) = if let Some(options) = merge {
            Rows::paired(tokens, first + 1..into, into + 1..end, options)
        } else {
            (
                Rows::new(tokens, first + 1..into),
                Rows::new(tokens, into + 1..end),
            )
        };
        let compact = merge.is_none()
            && expressions.breaks.is_empty()
            && targets.breaks.is_empty()
            && inline_width(&tokens[first..end]) <= RETURNING_MAX_WIDTH;
        Some(Self {
            first,
            into,
            end,
            expressions,
            targets,
            compact,
        })
    }

    pub(super) fn place(&self, index: usize) -> Option<(Gap, usize)> {
        if index == self.first || index == self.into && !self.compact {
            return Some((Gap::Line, 1));
        }
        if index > self.first && index < self.end {
            let rows = if index < self.into {
                &self.expressions
            } else {
                &self.targets
            };
            return Some(rows.place(index));
        }
        None
    }
}

struct Rows {
    breaks: Vec<usize>,
}

impl Rows {
    fn new(tokens: &[Lexeme<'_>], range: Range<usize>) -> Self {
        let end = range.end;
        let first = range.start;
        let mut start = first;
        let mut breaks = vec![start];
        let mut width = 0;
        let mut count = 0;
        let separators = outer_tokens(&tokens[range])
            .map(|index| index + first)
            .filter(|&index| tokens[index].text == ",")
            .chain(std::iter::once(end));
        for separator in separators {
            let length = inline_width(&tokens[start..separator]) + 2;
            if count == RETURNING_MAX_ITEMS || count > 0 && width + length > RETURNING_MAX_WIDTH {
                breaks.push(start);
                width = 0;
                count = 0;
            }
            width += length;
            count += 1;
            start = separator.saturating_add(1);
        }
        if breaks.len() == 1 {
            breaks.clear();
        }
        Self { breaks }
    }

    fn place(&self, index: usize) -> (Gap, usize) {
        if self.breaks.is_empty() {
            (Gap::Inline, 1)
        } else if self.breaks.binary_search(&index).is_ok() {
            (Gap::Line, 2)
        } else {
            (Gap::Inline, 2)
        }
    }

    fn paired(
        tokens: &[Lexeme<'_>],
        expressions: Range<usize>,
        targets: Range<usize>,
        options: FormatOptions,
    ) -> (Self, Self) {
        let expressions = comma_items(tokens, expressions);
        let targets = comma_items(tokens, targets);
        if expressions.len() != targets.len() {
            return (Self { breaks: Vec::new() }, Self { breaks: Vec::new() });
        }
        let indent = usize::from(options.indent_width.clamp(1, 32));
        let limit = (usize::from(options.line_width) / 2)
            .saturating_sub(indent * 2)
            .max(16);
        let mut expression_breaks = Vec::new();
        let mut target_breaks = Vec::new();
        let mut width = 0;
        for (index, (expression, target)) in expressions.iter().zip(&targets).enumerate() {
            let item_width = inline_width(&tokens[expression.clone()])
                .max(inline_width(&tokens[target.clone()]))
                + 2;
            if index == 0 || width + item_width - 1 > limit {
                expression_breaks.push(expression.start);
                target_breaks.push(target.start);
                width = 0;
            }
            width += item_width;
        }
        if expression_breaks.len() == 1 {
            expression_breaks.clear();
            target_breaks.clear();
        }
        (
            Self {
                breaks: expression_breaks,
            },
            Self {
                breaks: target_breaks,
            },
        )
    }
}
