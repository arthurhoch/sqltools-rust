use super::{
    FormatOptions, Gap, Lexeme, TokenKind,
    brick::{List, item_width, list},
    delete::Returning,
    inline_width, outer_tokens,
};

const SHORT_LIST_WIDTH: usize = 60;

pub(super) struct InsertLayout {
    placements: Vec<Placement>,
    pub(super) query: Option<usize>,
    pub(super) compact_select: Option<usize>,
}

#[derive(Clone, Copy, Default)]
struct Placement {
    depth: usize,
    gap: Option<Gap>,
}

impl InsertLayout {
    pub(super) fn new(tokens: &[Lexeme<'_>], options: FormatOptions) -> Self {
        let multi = tokens
            .iter()
            .skip(1)
            .find(|token| !token.comment())
            .is_some_and(|token| token.any_word(&["ALL", "FIRST"]));
        let mut outer = outer_tokens(tokens).peekable();
        let mut placements = vec![Placement::default(); tokens.len()];
        let mut depth = 0;
        let mut condition = false;
        let mut conditional_insert = false;
        let mut into_target = false;
        let mut query = None;
        let mut compact_select = None;
        let mut lists = Vec::new();
        for (index, &token) in tokens.iter().enumerate().skip(1) {
            while outer.peek().is_some_and(|&position| position < index) {
                outer.next();
            }
            let root = outer.next_if_eq(&index).is_some();
            let previous = tokens[index - 1];
            let mut gap = None;
            if root && token.any_word(&["RETURNING", "RETURN", "LOG"]) {
                depth = 1;
                gap = Some(Gap::OneLine);
                into_target = false;
            } else if root && token.word("REJECT") {
                depth = 2;
                gap = Some(Gap::Line);
            } else if root && query.is_none() && token.any_word(&["SELECT", "WITH"]) {
                query = Some(index);
                depth = 1;
                gap = Some(Gap::OneLine);
                into_target = false;
            } else if root
                && query.is_some_and(|query| tokens[query].word("WITH"))
                && token.word("SELECT")
                && inline_width(&tokens[index..]) <= SHORT_LIST_WIDTH
                && !tokens[index..].iter().any(|token| token.comment())
            {
                compact_select = Some(index);
            } else if root && query.is_none() && token.word("INTO") {
                into_target = true;
                if multi {
                    depth = 1 + usize::from(conditional_insert);
                    gap = Some(Gap::OneLine);
                } else if previous.text.starts_with("--") {
                    depth = 1;
                }
            } else if root && query.is_none() && token.word("VALUES") {
                into_target = false;
                depth = if multi {
                    2 + usize::from(conditional_insert)
                } else {
                    1
                };
                gap = Some(Gap::OneLine);
            } else if root && query.is_none() && multi && token.any_word(&["WHEN", "ELSE"]) {
                conditional_insert = true;
                condition = token.word("WHEN");
                depth = 1;
                gap = Some(Gap::OneLine);
            } else if root && query.is_none() && condition && token.any_word(&["AND", "OR"]) {
                depth = 2;
                gap = Some(Gap::OneLine);
            } else if root && query.is_none() && condition && token.word("THEN") {
                condition = false;
                gap = Some(Gap::Inline);
            } else if root
                && query.is_none()
                && token.text == "("
                && (into_target || previous.word("VALUES"))
            {
                let is_column_list = into_target;
                into_target = false;
                if let Some(list) = list(tokens, index) {
                    let close = if is_column_list { depth.max(1) } else { depth };
                    lists.push((list, close, is_column_list));
                }
            } else if root && query.is_none() && multi && token.comment() {
                depth = 1;
                gap = Some(Gap::OneLine);
            }
            if token.text == ";" {
                gap = Some(Gap::Inline);
            }
            placements[index] = Placement { depth, gap };
        }

        for (list_index, (list, close, columns)) in lists.iter().enumerate() {
            let pair_index = if *columns {
                list_index + 1
            } else {
                list_index.wrapping_sub(1)
            };
            let paired = lists
                .get(pair_index)
                .filter(|(other, _, other_columns)| {
                    *other_columns != *columns && other.items.len() == list.items.len()
                })
                .map(|(other, _, _)| other);
            plan_list(
                tokens,
                list,
                paired,
                *close,
                *columns,
                options,
                &mut placements,
            );
        }
        if let Some(returning) = Returning::for_insert(tokens) {
            for (index, placement) in placements.iter_mut().enumerate() {
                if let Some((gap, depth)) = returning.place(index) {
                    *placement = Placement {
                        gap: Some(gap),
                        depth,
                    };
                }
            }
        }
        Self {
            placements,
            query,
            compact_select,
        }
    }

    pub(super) fn place(&self, index: usize, gap: Gap, depth: usize) -> (Gap, usize) {
        let placement = self.placements[index];
        (placement.gap.unwrap_or(gap), depth + placement.depth)
    }

    pub(super) fn subquery_level(&self, opening: usize, previous: Lexeme<'_>) -> Option<usize> {
        if self.query.is_some_and(|query| opening >= query) || previous.word("INTO") {
            Some(1)
        } else {
            None
        }
    }
}

fn plan_list(
    tokens: &[Lexeme<'_>],
    list: &List,
    paired: Option<&List>,
    close: usize,
    columns: bool,
    options: FormatOptions,
    placements: &mut [Placement],
) {
    placements[list.open].gap = Some(if columns { Gap::Pad(0) } else { Gap::Inline });
    let contents = &tokens[list.open + 1..list.close];
    // The classic width counts both parentheses and treats the bind marker as a token.
    let bind_markers = contents
        .iter()
        .filter(|token| token.kind == TokenKind::Bind)
        .count();
    let wrap = inline_width(contents) + 2 + bind_markers > SHORT_LIST_WIDTH
        || !columns
            && options.brick_lists
            && paired.is_some_and(|columns| {
                inline_width(&tokens[columns.open + 1..columns.close]) > SHORT_LIST_WIDTH
            });
    if !wrap {
        for placement in &mut placements[list.open + 1..=list.close] {
            placement.gap = Some(Gap::Inline);
        }
        return;
    }
    let bricks = options.brick_lists && list.items.len() >= 5;

    let limit = usize::from(options.line_width.max(16));
    let max_items = usize::from(options.items_per_row.max(1));
    let mut count = 0;
    let mut width = 0;
    for (index, item) in list.items.iter().enumerate() {
        for placement in &mut placements[item.clone()] {
            *placement = Placement {
                gap: Some(Gap::Inline),
                depth: close + 1,
            };
        }
        let group_item = if columns {
            item
        } else {
            paired.map_or(item, |columns| &columns.items[index])
        };
        let length = item_width(tokens, group_item);
        if count == 0 || !bricks || count == max_items || width + length > limit {
            placements[item.start].gap = Some(Gap::OneLine);
            count = 0;
            width = 0;
        }
        count += 1;
        width += length;
    }
    placements[list.close] = Placement {
        gap: Some(Gap::OneLine),
        depth: close,
    };
}
