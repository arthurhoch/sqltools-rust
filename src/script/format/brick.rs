use std::ops::Range;

use super::{FormatOptions, Gap, Lexeme, inline_width};

pub(super) struct LinkedInsert {
    columns: List,
    values: List,
    values_keyword: usize,
    row_starts: Vec<usize>,
}

impl LinkedInsert {
    pub(super) fn in_merge(tokens: &[Lexeme<'_>], options: FormatOptions) -> Option<Self> {
        let mut depth = 0_usize;
        for (index, token) in tokens.iter().copied().enumerate() {
            if depth == 0
                && token.word("INSERT")
                && let Some(layout) = Self::at(tokens, index + 1, options)
            {
                return Some(layout);
            }
            match token.text {
                "(" => depth += 1,
                ")" => depth = depth.checked_sub(1)?,
                _ => {}
            }
        }
        None
    }

    fn at(tokens: &[Lexeme<'_>], first: usize, options: FormatOptions) -> Option<Self> {
        let columns = list(tokens, first)?;
        let values_keyword = columns.close + 1;
        if !tokens.get(values_keyword)?.word("VALUES") {
            return None;
        }
        let values = list(tokens, values_keyword + 1)?;
        if columns.items.len() < 5 || columns.items.len() != values.items.len() {
            return None;
        }

        let mut row_starts = vec![0];
        let mut row_width = 0;
        let mut count = 0;
        let max_items = usize::from(options.items_per_row.max(1));
        let indents = 4 * usize::from(options.indent_width.clamp(1, 32));
        let max_width = usize::from(options.line_width)
            .saturating_sub(indents)
            .max(16);
        for (index, (column, value)) in columns.items.iter().zip(&values.items).enumerate() {
            let width = item_width(tokens, column).max(item_width(tokens, value));
            if count == max_items || count > 0 && row_width + width > max_width {
                row_starts.push(index);
                row_width = 0;
                count = 0;
            }
            row_width += width;
            count += 1;
        }
        (row_starts.len() > 1).then_some(Self {
            columns,
            values,
            values_keyword,
            row_starts,
        })
    }

    pub(super) fn placement(&self, index: usize) -> Option<(Gap, usize)> {
        if index == self.values_keyword || index == self.columns.close || index == self.values.close
        {
            return Some((Gap::Line, 3));
        }
        for list in [&self.columns, &self.values] {
            if list.open < index && index < list.close {
                let starts_row = list
                    .items
                    .binary_search_by_key(&index, |item| item.start)
                    .is_ok_and(|item| self.row_starts.binary_search(&item).is_ok());
                return Some((if starts_row { Gap::Line } else { Gap::Inline }, 4));
            }
        }
        None
    }
}

pub(super) struct List {
    pub(super) open: usize,
    pub(super) close: usize,
    pub(super) items: Vec<Range<usize>>,
}

pub(super) fn list(tokens: &[Lexeme<'_>], open: usize) -> Option<List> {
    if tokens.get(open)?.text != "(" {
        return None;
    }
    let mut start = open + 1;
    let mut depth = 1_usize;
    let mut items = Vec::new();
    for (index, token) in tokens.iter().copied().enumerate().skip(start) {
        match token.text {
            "(" => depth += 1,
            ")" if depth == 1 && index > start => {
                items.push(start..index);
                return Some(List {
                    open,
                    close: index,
                    items,
                });
            }
            ")" if depth == 1 => return None,
            ")" => depth -= 1,
            "," if depth == 1 && index > start => {
                items.push(start..index);
                start = index + 1;
            }
            _ if token.any_word(&["SELECT", "WITH"]) => return None,
            _ => {}
        }
    }
    None
}

pub(super) fn item_width(tokens: &[Lexeme<'_>], item: &Range<usize>) -> usize {
    inline_width(&tokens[item.clone()]) + 2
}
