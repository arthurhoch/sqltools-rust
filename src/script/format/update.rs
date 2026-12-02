use std::ops::Range;

use super::{FormatOptions, Gap, Lexeme, inline_width, lex, outer_tokens};

pub(super) struct UpdateLayout {
    set: usize,
    set_end: usize,
    returning_end: usize,
    widest_lhs: usize,
    assignments: Vec<Assignment>,
}

struct Assignment {
    span: Range<usize>,
    equals: usize,
    lhs_width: usize,
    multiline_case: bool,
}

impl UpdateLayout {
    pub(super) fn new(tokens: &[Lexeme<'_>]) -> Option<Self> {
        Self::from_set(tokens, false)
    }

    pub(super) fn in_merge(tokens: &[Lexeme<'_>]) -> Option<Self> {
        Self::from_set(tokens, true)
    }

    fn from_set(tokens: &[Lexeme<'_>], merge: bool) -> Option<Self> {
        let mut outer = outer_tokens(tokens);
        let set = outer.find(|&index| tokens[index].word("SET"))?;
        let mut start = set + 1;
        let mut equals = None;
        let mut set_end = tokens.len();
        let mut returning_end = tokens.len();
        let mut assignments = Vec::new();
        for index in outer {
            let token = tokens[index];
            if token.any_word(&["LOG", "REJECT"]) || token.text == ";" {
                set_end = set_end.min(index);
                returning_end = returning_end.min(index);
            }
            if token.any_word(&["WHERE", "RETURNING"])
                || merge && token.any_word(&["WHEN", "DELETE"])
            {
                set_end = set_end.min(index);
            }
            if index > set_end {
                continue;
            }
            if token.text == "=" && equals.is_none() {
                equals = Some(index);
            }
            if token.text == "," || index == set_end {
                assignments.push(assignment(tokens, start..index, equals.take()?)?);
                start = index + 1;
            }
        }
        if let Some(equals) = equals {
            assignments.push(assignment(tokens, start..set_end, equals)?);
        }
        let widest_lhs = assignments.iter().map(|item| item.lhs_width).max()?;
        Some(Self {
            set,
            set_end,
            returning_end,
            widest_lhs,
            assignments,
        })
    }

    pub(super) fn covers_set(&self, index: usize) -> bool {
        (self.set..self.set_end).contains(&index)
    }

    pub(super) fn placement(
        &self,
        tokens: &[Lexeme<'_>],
        index: usize,
        root_level: usize,
        gap: Gap,
        depth: usize,
        options: FormatOptions,
    ) -> (Gap, usize) {
        let token = tokens[index];
        if index == self.set {
            return (Gap::Line, root_level + 1);
        }
        if index > self.set && index < self.set_end {
            let assignment_index = self
                .assignments
                .partition_point(|item| item.span.start <= index);
            if let Some(item) = assignment_index
                .checked_sub(1)
                .map(|index| &self.assignments[index])
            {
                if index == item.span.start {
                    return (Gap::Line, root_level + 2);
                }
                if index == item.equals {
                    return (
                        Gap::Pad(self.widest_lhs - item.lhs_width + 1),
                        root_level + 2,
                    );
                }
                if item.multiline_case && index > item.equals && index < item.span.end {
                    let indent = usize::from(options.indent_width.clamp(1, 32));
                    let equals_column = (root_level + 2) * indent + self.widest_lhs + 1;
                    let case_column = (equals_column / indent + 1) * indent;
                    if let Some(gap) = case_gap(tokens, index, item, case_column, indent) {
                        return (gap, root_level + 2);
                    }
                }
            }
            return (gap, root_level + 2);
        }
        if index >= self.set_end && index < self.returning_end {
            return (gap, depth + 1);
        }
        if index >= self.returning_end && token.word("REJECT") {
            return (Gap::Line, root_level + 1);
        }
        if index == self.returning_end && token.word("LOG") {
            return (Gap::Line, root_level);
        }
        if index < self.set && index > 0 && tokens[index - 1].text.starts_with("--") {
            return (gap, root_level + 1);
        }
        (gap, depth)
    }

    pub(super) fn subquery_level(&self, opening: usize) -> Option<usize> {
        (opening > self.set && opening < self.returning_end).then_some(2)
    }
}

fn assignment(tokens: &[Lexeme<'_>], span: Range<usize>, equals: usize) -> Option<Assignment> {
    if span.start >= equals || equals + 1 >= span.end {
        return None;
    }
    let lhs = &tokens[span.start..equals];
    if lhs[0].comment()
        || lhs[1..]
            .iter()
            .any(|token| token.comment() || token.leading.contains('\n'))
    {
        return None;
    }
    let rhs = &tokens[equals + 1..span.end];
    let multiline_case = rhs[0].word("CASE")
        && rhs.last().is_some_and(|token| token.word("END"))
        && (rhs[0].leading.contains('\n')
            || inline_width(&rhs[..rhs.len() - 1]) > 40
            || rhs.iter().any(|token| token.comment()));
    Some(Assignment {
        span,
        equals,
        lhs_width: inline_width(lhs),
        multiline_case,
    })
}

fn case_gap(
    tokens: &[Lexeme<'_>],
    index: usize,
    item: &Assignment,
    column: usize,
    indent: usize,
) -> Option<Gap> {
    let token = tokens[index];
    let start = item.equals + 1;
    let end = item.span.end;
    if index == start || token.word("END") && index + 1 == end {
        return Some(Gap::LineAt(column));
    }
    if token.any_word(&["WHEN", "ELSE"]) {
        return Some(Gap::LineAt(column + indent));
    }
    if token.word("THEN") {
        let branch_start = tokens[start..index]
            .iter()
            .rposition(|token| token.word("WHEN"))?
            + start;
        let branch_end = tokens[index + 1..end]
            .iter()
            .position(|token| token.any_word(&["WHEN", "ELSE", "END"]))
            .map_or(end, |offset| index + 1 + offset);
        let branch = &tokens[branch_start..branch_end];
        if inline_width(branch) > 40 || branch.iter().any(|token| token.comment()) {
            return Some(Gap::LineAt(column + indent * 2));
        }
        return Some(Gap::Inline);
    }
    None
}

pub(super) fn align_comments(source: &mut String, start: usize) {
    let mut previous: Option<Lexeme<'_>> = None;
    let mut offset = start;
    let mut comment_ranges = Vec::new();
    for token in lex(&source[start..]) {
        offset += token.leading.len();
        if token.text.starts_with("--") {
            let line_start = source[start..offset]
                .rfind('\n')
                .map_or(start, |offset| start + offset + 1);
            let content = source[line_start..offset].trim_end();
            let follows_command = !token.leading.contains('\n')
                && previous.is_some_and(|previous| {
                    previous.any_word(&["SELECT", "UPDATE", "DELETE", "INSERT", "MERGE"])
                });
            comment_ranges.push((
                line_start + content.len()..offset,
                line_start,
                !follows_command && offset > line_start,
            ));
        }
        offset += token.text.len();
        previous = Some(token);
    }
    if !comment_ranges.iter().any(|&(_, _, align)| align) {
        return;
    }
    let max_column = source[start..]
        .split_inclusive('\n')
        .scan(start, |line_start, line| {
            let line_number = *line_start;
            *line_start += line.len();
            Some((line_number, line))
        })
        .map(|(line_start, line)| {
            let content =
                match comment_ranges.binary_search_by_key(&line_start, |(_, start, _)| *start) {
                    Ok(index) if comment_ranges[index].2 => {
                        &source[line_start..comment_ranges[index].0.start]
                    }
                    Ok(_) => "",
                    Err(_) => line.trim_end(),
                };
            content.chars().count()
        })
        .max()
        .unwrap_or(0);
    for (range, line_start, align) in comment_ranges.into_iter().rev() {
        if align {
            let column = source[line_start..range.start].chars().count();
            source.replace_range(range, &" ".repeat(max_column - column + 1));
        }
    }
}
