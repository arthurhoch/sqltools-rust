use super::{
    Gap, Lexeme, Writer, inline_width, lex, outer_tokens,
    projection::{alias_start, projected_items},
};

const COMPACT_CASE_WIDTH: usize = 40;

pub(super) struct CaseLayout {
    plans: Vec<Option<CasePlan>>,
    frames: Vec<CaseFrame>,
    plsql: bool,
}

struct CasePlan {
    end: usize,
    compact: bool,
    long_branches: Vec<usize>,
    condition_connectors: Vec<usize>,
}

struct CaseFrame {
    start: usize,
    end: usize,
    level: usize,
    content_level: usize,
    compact: bool,
    closing_parenthesis: Option<usize>,
}

impl CaseLayout {
    pub(super) fn new(tokens: &[Lexeme<'_>]) -> Self {
        Self::with_context(tokens, false)
    }

    fn with_context(tokens: &[Lexeme<'_>], plsql: bool) -> Self {
        let mut plans: Vec<Option<CasePlan>> = (0..tokens.len()).map(|_| None).collect();
        let mut pending = Vec::new();
        for (index, token) in tokens.iter().copied().enumerate() {
            if token.word("CASE") {
                pending.push((index, Vec::new()));
            } else if token.word("END") {
                if let Some((start, branches)) = pending.pop() {
                    let compact = inline_width(&tokens[start..index]) <= COMPACT_CASE_WIDTH
                        && !tokens[start..index].iter().any(|token| token.comment());
                    let (long_branches, condition_connectors) =
                        branch_breaks(tokens, branches, index, plsql);
                    plans[start] = Some(CasePlan {
                        end: index,
                        compact,
                        long_branches,
                        condition_connectors,
                    });
                }
            } else if token.any_word(&["WHEN", "THEN", "ELSE"])
                && let Some((_, branches)) = pending.last_mut()
            {
                branches.push(index);
            }
        }
        Self {
            plans,
            frames: Vec::new(),
            plsql,
        }
    }

    pub(super) fn place(
        &mut self,
        tokens: &[Lexeme<'_>],
        index: usize,
        candidate: (Gap, usize),
        projection_level: Option<usize>,
    ) -> (Gap, usize) {
        let token = tokens[index];
        if let Some(frame) = self
            .frames
            .pop_if(|frame| frame.closing_parenthesis == Some(index))
        {
            return (Gap::OneLine, frame.level.saturating_sub(1));
        }
        if let Some(plan) = &self.plans[index] {
            let previous = tokens[..index]
                .iter()
                .rev()
                .copied()
                .find(|token| !token.comment());
            let has_parenthesis = previous.is_some_and(|previous| previous.text == "(");
            let parenthesized_projection = has_parenthesis && projection_level.is_some();
            let compact = plan.compact && !(self.plsql && !self.frames.is_empty());
            let level = if let Some(parent) = self.frames.last() {
                parent.content_level
                    + usize::from(
                        !compact
                            && previous.is_some_and(|previous| {
                                previous.text == "("
                                    || previous.any_word(&["THEN", "ELSE"])
                                    || self.plsql && previous.word("WHEN")
                            }),
                    )
            } else {
                projection_level.unwrap_or(candidate.1)
                    + usize::from(!compact && parenthesized_projection)
            };
            let closing_parenthesis = if !compact
                && has_parenthesis
                && (!self.frames.is_empty() || parenthesized_projection)
                && tokens
                    .get(plan.end + 1)
                    .is_some_and(|next| next.text == ")")
            {
                Some(plan.end + 1)
            } else {
                None
            };
            let gap = if compact {
                if self.frames.is_empty() {
                    candidate.0
                } else {
                    Gap::Inline
                }
            } else if self.frames.is_empty() && projection_level.is_none() && !has_parenthesis {
                candidate.0
            } else {
                Gap::OneLine
            };
            self.frames.push(CaseFrame {
                start: index,
                end: plan.end,
                level,
                content_level: level,
                compact,
                closing_parenthesis,
            });
            return (gap, level);
        }
        let Some(frame) = self.frames.last_mut() else {
            return candidate;
        };
        if index == frame.end {
            let gap = if frame.compact {
                Gap::Inline
            } else {
                Gap::OneLine
            };
            let level = frame.level;
            if frame.closing_parenthesis.is_none() {
                self.frames.pop();
            }
            return (gap, level);
        }
        if frame.compact {
            return (Gap::Inline, frame.level);
        }
        if token.any_word(&["WHEN", "ELSE"]) {
            frame.content_level = frame.level + 1;
            return (Gap::OneLine, frame.content_level);
        }
        let plan = self.plans[frame.start].as_ref().expect("active CASE plan");
        if token.word("THEN") {
            if self.plsql && tokens[index - 1].word("END") {
                return (Gap::OneLine, frame.content_level);
            }
            if plan.long_branches.binary_search(&index).is_ok() {
                frame.content_level = frame.level + 2;
                return (Gap::OneLine, frame.content_level);
            }
            return (Gap::Inline, frame.content_level);
        }
        if plan.condition_connectors.binary_search(&index).is_ok() {
            return (Gap::OneLine, frame.content_level);
        }
        let gap = if token.comment() {
            Gap::KeepLine
        } else {
            Gap::Inline
        };
        (gap, frame.content_level)
    }
}

fn branch_breaks(
    tokens: &[Lexeme<'_>],
    branches: Vec<usize>,
    end: usize,
    plsql: bool,
) -> (Vec<usize>, Vec<usize>) {
    let mut when = None;
    let mut multiline = Vec::new();
    let mut connectors = Vec::new();
    for (index, &branch) in branches.iter().enumerate() {
        if tokens[branch].word("WHEN") {
            when = Some(branch);
        } else if tokens[branch].word("THEN")
            && let Some(start) = when.take()
        {
            let finish = branches.get(index + 1).copied().unwrap_or(end);
            let range = &tokens[start..finish];
            if plsql && range.iter().any(|token| token.word("CASE")) {
                continue;
            }
            if inline_width(range) > COMPACT_CASE_WIDTH || range.iter().any(|token| token.comment())
            {
                multiline.push(branch);
                let mut between = false;
                for offset in outer_tokens(&tokens[start + 1..branch]) {
                    let index = start + 1 + offset;
                    if tokens[index].word("BETWEEN") {
                        between = true;
                    } else if tokens[index].word("AND") && std::mem::take(&mut between) {
                        continue;
                    } else if tokens[index].any_word(&["AND", "OR"]) {
                        connectors.push(index);
                    }
                }
            }
        }
    }
    (multiline, connectors)
}

pub(super) fn emit_assignment<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    indentation: usize,
    gap: Gap,
) -> bool {
    let Some(assignment) = outer_tokens(tokens).find(|&index| tokens[index].text == ":=") else {
        return false;
    };
    let expression = &tokens[assignment + 1..];
    if !expression.first().is_some_and(|token| token.word("CASE")) {
        return false;
    }
    let mut layout = CaseLayout::with_context(expression, true);
    let Some(plan) = &layout.plans[0] else {
        return false;
    };
    let [last] = &expression[plan.end + 1..] else {
        return false;
    };
    if last.text != ";" {
        return false;
    }

    writer.verbatim(&tokens[..=assignment], indentation, gap);
    let start = writer.column().saturating_sub(writer.base) + 1;
    let indent_width = usize::from(writer.options.indent_width.clamp(1, 32));
    for (index, &token) in expression.iter().enumerate() {
        let (gap, level) = layout.place(expression, index, (Gap::Inline, 0), None);
        let gap = if matches!(gap, Gap::OneLine | Gap::Line)
            || matches!(gap, Gap::KeepLine) && token.leading.contains('\n')
        {
            Gap::LineAt(start + level * indent_width)
        } else {
            gap
        };
        writer.push(token, indentation, gap);
    }
    true
}

pub(super) fn align_projected_aliases(output: &mut String, start: usize) {
    let tokens = lex(&output[start..]);
    let mut offset = start;
    let positions: Vec<_> = tokens
        .iter()
        .map(|token| {
            offset += token.leading.len();
            let position = offset;
            offset += token.text.len();
            position
        })
        .collect();
    let top: Vec<_> = outer_tokens(&tokens).collect();
    let mut replacements = Vec::new();
    for (offset, &select) in top
        .iter()
        .enumerate()
        .filter(|&(_, &index)| tokens[index].word("SELECT"))
    {
        let end = top[offset + 1..]
            .iter()
            .copied()
            .find(|&index| {
                tokens[index].any_word(&["FROM", "INTO", "UNION", "INTERSECT", "MINUS"])
                    || tokens[index].text == ";"
            })
            .unwrap_or(tokens.len());
        let mut candidates = Vec::new();
        let mut widest_projection = 0;
        let items = projected_items(&tokens, select + 1..end);
        let first_item = items.first().map(|item| item.start);
        let multiline_scalar = items.iter().any(|item| {
            let [opening, query @ ..] = &tokens[item.clone()] else {
                return false;
            };
            opening.text == "("
                && query
                    .iter()
                    .find(|token| !token.comment())
                    .is_some_and(|token| token.any_word(&["SELECT", "WITH"]))
                && query.iter().any(|token| token.leading.contains('\n'))
        });
        for range in items {
            let item = &tokens[range.clone()];
            let alias = alias_start(item).map(|alias| range.start + alias);
            let expression = range.start..alias.unwrap_or(range.end);
            if expression.is_empty()
                || !multiline_scalar
                    && (!tokens[expression.clone()]
                        .iter()
                        .any(|token| token.word("CASE"))
                        || !tokens[expression.clone()]
                            .iter()
                            .any(|token| token.leading.contains('\n')))
            {
                continue;
            }
            let code_start = output[..positions[range.start]]
                .rfind('\n')
                .map_or(start, |index| index + 1);
            let compact_selector = first_item == Some(range.start)
                && item.first().is_some_and(|token| token.word("CASE"))
                && item.get(1).is_some_and(|token| token.word("CASE"));
            let last_token = expression.end - 1;
            let code_end = positions[last_token] + tokens[last_token].text.len();
            if code_end <= code_start {
                continue;
            }
            let mut comments = expression
                .filter(|&index| tokens[index].text.starts_with("--"))
                .peekable();
            let mut line_start = code_start;
            let mut width = 0;
            let mut last = 0;
            for line in output[code_start..code_end].split_inclusive('\n') {
                let end = line_start + line.len();
                let code_end = comments
                    .next_if(|&index| positions[index] < end)
                    .map_or(end, |index| positions[index]);
                let code = output[line_start..code_end].trim_end();
                // The classic alignment pass ends the selector row before its nested END.
                let selector_width = (compact_selector && line_start == code_start)
                    .then(|| code.len().checked_sub("END".len()))
                    .flatten()
                    .filter(|&end| {
                        code.get(end..)
                            .is_some_and(|word| word.eq_ignore_ascii_case("END"))
                            && code[..end].ends_with(' ')
                    });
                last = code[..selector_width.unwrap_or(code.len())].chars().count();
                width = width.max(last);
                line_start = end;
            }
            widest_projection = widest_projection.max(width);
            if let Some(alias) = alias.filter(|&alias| !tokens[alias].leading.contains('\n')) {
                candidates.push((code_end..positions[alias], last, tokens[alias].word("AS")));
            }
        }
        let align_names = multiline_scalar && candidates.iter().any(|&(_, _, explicit)| explicit);
        replacements.extend(candidates.into_iter().map(|(range, last, explicit)| {
            let anchor = widest_projection
                + usize::from(multiline_scalar)
                + 3 * usize::from(align_names && !explicit);
            (range, anchor.saturating_sub(last).max(1))
        }));
    }
    for (range, padding) in replacements.into_iter().rev() {
        output.replace_range(range, &" ".repeat(padding));
    }
}
