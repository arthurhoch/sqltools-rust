use super::{FormatOptions, Gap, Lexeme, comma_items, inline_width, outer_tokens};

pub(super) struct ProjectionLayout {
    rows: Vec<usize>,
    alias_columns: Vec<(usize, usize)>,
    alias_width: usize,
}

impl ProjectionLayout {
    pub(super) fn new(
        tokens: &[Lexeme<'_>],
        start: usize,
        depth: usize,
        options: FormatOptions,
    ) -> Self {
        let end = outer_tokens(&tokens[start..])
            .map(|index| start + index)
            .find(|&index| tokens[index].word("FROM") || matches!(tokens[index].text, ")" | ";"))
            .unwrap_or(tokens.len());
        let items = comma_items(tokens, start..end);
        let has_comments = tokens[start..end].iter().any(|token| token.comment());
        let alias_columns: Vec<_> = items
            .iter()
            .filter_map(|range| {
                let offset = outer_tokens(&tokens[range.clone()])
                    .find(|&index| tokens[range.start + index].word("AS"))?;
                let alias = range.start + offset;
                Some((alias, inline_width(&tokens[range.start..alias])))
            })
            .collect();
        let alias_width = alias_columns
            .iter()
            .map(|&(_, width)| width)
            .max()
            .unwrap_or_default();
        let rows = if items.len() < 5 || has_comments || !alias_columns.is_empty() {
            items.iter().map(|item| item.start).collect()
        } else {
            let indent_width = usize::from(options.indent_width.clamp(1, 32));
            let line_width = usize::from(options.line_width)
                .saturating_sub((depth + 1) * indent_width)
                .max(16);
            let max_items = usize::from(options.items_per_row.max(1));
            let mut width = 0;
            let mut count = 0;
            let mut rows = Vec::new();
            for item in items {
                let length = inline_width(&tokens[item.clone()]) + 2;
                if count == 0 || count == max_items || width + length > line_width {
                    rows.push(item.start);
                    count = 0;
                    width = 0;
                }
                width += length;
                count += 1;
            }
            rows
        };
        let alias_columns = if has_comments {
            Vec::new()
        } else {
            alias_columns
        };
        Self {
            rows,
            alias_columns,
            alias_width,
        }
    }

    pub(super) fn place(&self, index: usize) -> Gap {
        if self.rows.binary_search(&index).is_ok() {
            Gap::Line
        } else if let Ok(alias) = self
            .alias_columns
            .binary_search_by_key(&index, |&(index, _)| index)
        {
            Gap::Pad(self.alias_width - self.alias_columns[alias].1 + 1)
        } else {
            Gap::Inline
        }
    }
}
