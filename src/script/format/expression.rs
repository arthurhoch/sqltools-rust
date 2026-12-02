use super::{Gap, Lexeme, TokenKind, Writer, case, comma_items, inline_width, outer_tokens};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StatementLayout {
    Regular,
    WrappedCall,
}

#[derive(Clone, Copy)]
struct Wrap {
    width: usize,
    column: usize,
    continuation: usize,
}

pub(super) fn emit_statement<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    level: usize,
    first_gap: Gap,
) -> Option<StatementLayout> {
    let (last, body) = tokens.split_last()?;
    if last.text != ";" {
        return None;
    }
    if body
        .iter()
        .any(|token| token.comment() || token.text.starts_with('$') || token.text.contains('\n'))
    {
        return None;
    }
    let assignment = outer_tokens(body).find(|&index| body[index].text == ":=");
    let is_return = body.first().is_some_and(|token| token.word("RETURN"));
    let value_start = assignment.map_or(usize::from(is_return), |index| index + 1);
    if let Some(index) = assignment {
        if !accessor(&body[..index]) {
            return None;
        }
        if case::emit_assignment(tokens, writer, level, first_gap) {
            return Some(StatementLayout::Regular);
        }
    } else if !is_return && (!body.last().is_some_and(|token| token.text == ")") || !accessor(body))
    {
        return None;
    }

    let width = usize::from(writer.options.line_width);
    let column = indentation(writer, level);
    if width > 0 && column + inline_width(tokens) > width {
        let wrap = Wrap {
            width,
            column,
            continuation: column + step(writer),
        };
        let values = &body[value_start..];
        if let Some(open) = call_opening(values) {
            emit_call(tokens, value_start + open, writer, level, first_gap, width);
            return Some(StatementLayout::WrappedCall);
        }
        if outer_tokens(values).any(|index| values[index].text == "||") {
            emit_concat(tokens, writer, level, first_gap, wrap);
            return Some(StatementLayout::Regular);
        }
        if assignment.is_some() || is_return {
            emit_math(tokens, writer, level, first_gap, wrap, 0);
            return Some(StatementLayout::Regular);
        }
    }

    writer.push(tokens[0], level, first_gap);
    for (index, &token) in tokens.iter().enumerate().skip(1) {
        let mut token = token;
        let gap = if token.text == "(" && tokens[index - 1].word("IN") && token.leading.is_empty() {
            Gap::Pad(0)
        } else {
            if token.text == "(" && tokens[index - 1].word("RETURN") {
                token.leading = "";
            }
            Gap::Flat
        };
        writer.push(token, level, gap);
    }
    Some(StatementLayout::Regular)
}

fn accessor(tokens: &[Lexeme<'_>]) -> bool {
    let mut needs_name = true;
    for index in outer_tokens(tokens) {
        let token = tokens[index];
        if needs_name
            && matches!(
                token.kind,
                TokenKind::Word | TokenKind::Identifier | TokenKind::Bind
            )
        {
            needs_name = false;
        } else if !needs_name && token.text == "." {
            needs_name = true;
        } else if needs_name || token.text != "(" {
            return false;
        }
    }
    !needs_name
}

fn call_opening(tokens: &[Lexeme<'_>]) -> Option<usize> {
    if tokens.last()?.text != ")" || !accessor(tokens) {
        return None;
    }
    outer_tokens(tokens)
        .filter(|&index| tokens[index].text == "(")
        .last()
}

fn emit_call<'a>(
    tokens: &[Lexeme<'a>],
    opening: usize,
    writer: &mut Writer<'a>,
    level: usize,
    first_gap: Gap,
    width: usize,
) {
    let closing = tokens.len() - 2;
    let parameters = comma_items(tokens, opening + 1..closing);
    emit_flat(&tokens[..opening], writer, level, first_gap);
    let mut open = tokens[opening];
    open.leading = "";
    writer.push(open, level, Gap::Flat);
    let continuation = writer.visual_column();
    for (index, parameter) in parameters.into_iter().enumerate() {
        let argument = &tokens[parameter.clone()];
        let comma = parameter.end < closing;
        let length = inline_width(argument) + usize::from(comma);
        let column = writer.visual_column();
        let new_line = index != 0 && column + 2 + length > width;
        let gap = if new_line {
            Gap::LineAt(continuation.saturating_sub(writer.base))
        } else {
            Gap::Flat
        };
        let start = if new_line {
            continuation
        } else {
            column + usize::from(index != 0)
        };
        if start + length > width && outer_tokens(argument).any(|at| argument[at].text == "||") {
            let wrap = Wrap {
                width,
                column: start,
                continuation: continuation + step(writer),
            };
            emit_concat(argument, writer, level, gap, wrap);
        } else {
            emit_flat(argument, writer, level, gap);
        }
        if comma {
            writer.push(tokens[parameter.end], level, Gap::Flat);
        }
    }
    emit_flat(&tokens[closing..], writer, level, Gap::Flat);
}

fn emit_concat<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    level: usize,
    first_gap: Gap,
    wrap: Wrap,
) {
    let Wrap {
        width,
        column,
        continuation,
    } = wrap;
    let operators: Vec<_> = outer_tokens(tokens)
        .filter(|&index| tokens[index].text == "||")
        .collect();
    let preferred = |at: usize| {
        let (left, right) = literal_sides(tokens, at);
        left == right
    };
    let mut starts = std::iter::once(0)
        .chain(operators.iter().copied().filter(|&at| preferred(at)))
        .chain(std::iter::once(tokens.len()))
        .peekable();
    let mut gap = first_gap;
    let mut current_column = column;
    let line = Gap::LineAt(continuation.saturating_sub(writer.base));
    while let Some(start) = starts.next() {
        let Some(&end) = starts.peek() else { break };
        let length = inline_width(&tokens[start..end]);
        if start != 0 {
            let (left, right) = literal_sides(tokens, start);
            let new_line = left && right || current_column + 3 + length > width;
            gap = if new_line { line } else { Gap::Flat };
            if new_line {
                current_column = continuation;
            }
        }
        if current_column + length <= width {
            emit_flat(&tokens[start..end], writer, level, gap);
        } else {
            let start_operator = operators.partition_point(|&at| at <= start);
            let mut breaks = operators[start_operator..]
                .iter()
                .copied()
                .take_while(|&at| at < end)
                .chain(std::iter::once(end))
                .peekable();
            let first_end = breaks.peek().copied().unwrap_or(end);
            emit_flat(&tokens[start..first_end], writer, level, gap);
            while let Some(at) = breaks.next() {
                let Some(&next) = breaks.peek() else { break };
                let length = inline_width(&tokens[at..next]);
                let gap = if writer.visual_column() + 1 + length > width {
                    line
                } else {
                    Gap::Flat
                };
                emit_flat(&tokens[at..next], writer, level, gap);
            }
        }
        current_column = writer.visual_column();
    }
}

fn literal_sides(tokens: &[Lexeme<'_>], at: usize) -> (bool, bool) {
    (
        at > 0 && tokens[at - 1].kind == TokenKind::Literal,
        tokens
            .get(at + 1)
            .is_some_and(|token| token.kind == TokenKind::Literal),
    )
}

pub(super) fn emit_condition<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    level: usize,
) -> bool {
    let width = usize::from(writer.options.line_width);
    let column = writer.visual_column() + 1;
    if width == 0
        || column + inline_width(tokens) <= width
        || tokens
            .iter()
            .any(|token| token.comment() || token.text.contains('\n'))
    {
        return false;
    }
    let wrap = Wrap {
        width,
        column,
        continuation: indentation(writer, level + 1),
    };
    emit_math(tokens, writer, level, Gap::Flat, wrap, 0);
    true
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Operator {
    Product,
    Sum,
    Boolean,
}

fn emit_math<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    level: usize,
    first_gap: Gap,
    wrap: Wrap,
    nesting: usize,
) {
    let Wrap {
        width,
        column,
        continuation,
    } = wrap;
    if tokens.is_empty() {
        return;
    }
    if column + inline_width(tokens) <= width || nesting == 32 {
        emit_flat(tokens, writer, level, first_gap);
        return;
    }
    let mut between = false;
    let mut operators = Vec::new();
    for index in outer_tokens(tokens) {
        let token = tokens[index];
        if token.word("BETWEEN") {
            between = true;
        } else if index != 0 && !(token.word("AND") && std::mem::take(&mut between)) {
            let kind = if token.any_word(&["AND", "OR"]) {
                Operator::Boolean
            } else if matches!(token.text, "+" | "-") && may_break_sum(tokens, index) {
                Operator::Sum
            } else if matches!(token.text, "*" | "/") {
                Operator::Product
            } else {
                continue;
            };
            operators.push((index, kind));
        }
    }
    let strongest = operators.iter().map(|&(_, kind)| kind).max();
    let mut operators = operators
        .into_iter()
        .filter(|&(_, kind)| Some(kind) == strongest)
        .map(|(index, _)| index)
        .chain(std::iter::once(tokens.len()))
        .peekable();
    let line = Gap::LineAt(continuation.saturating_sub(writer.base));
    let mut index = 0;
    while let Some(&token) = tokens.get(index) {
        let mut gap = if index == 0 { first_gap } else { Gap::Flat };
        if operators.next_if_eq(&index).is_some() {
            let end = operators.peek().copied().unwrap_or(tokens.len());
            let width_with_operators = tokens[index..end]
                .iter()
                .map(|token| 1 + token.text.chars().count())
                .sum::<usize>();
            if strongest == Some(Operator::Boolean)
                || writer.visual_column() + width_with_operators > width
            {
                gap = line;
            }
        }
        if token.text == "("
            && let Some(end) = outer_tokens(&tokens[index + 1..])
                .find(|&offset| tokens[index + 1 + offset].text == ")")
                .map(|offset| index + 1 + offset)
        {
            let contents = &tokens[index + 1..end];
            if contents.is_empty() || writer.visual_column() + 3 + inline_width(contents) <= width {
                emit_flat(&tokens[index..=end], writer, level, gap);
            } else {
                writer.push(token, level, gap);
                let inner = continuation + step(writer);
                emit_math(
                    contents,
                    writer,
                    level,
                    Gap::LineAt(inner.saturating_sub(writer.base)),
                    Wrap {
                        width,
                        column: inner,
                        continuation: inner,
                    },
                    nesting + 1,
                );
                emit_flat(&tokens[end..=end], writer, level, line);
            }
            index = end + 1;
        } else {
            emit_flat(&tokens[index..=index], writer, level, gap);
            index += 1;
        }
    }
}

fn may_break_sum(tokens: &[Lexeme<'_>], index: usize) -> bool {
    let previous = tokens[index - 1];
    if previous.kind == TokenKind::Word
        && previous.text.starts_with(|ch: char| ch.is_ascii_digit())
        && previous.text.ends_with(['e', 'E'])
        && tokens[index].leading.is_empty()
    {
        return false;
    }
    !matches!(
        previous.text,
        "(" | "," | ":=" | "=>" | "=" | "+" | "-" | "*" | "/"
    )
}

fn emit_flat<'a>(tokens: &[Lexeme<'a>], writer: &mut Writer<'a>, level: usize, gap: Gap) {
    for (index, &token) in tokens.iter().enumerate() {
        writer.push(token, level, if index == 0 { gap } else { Gap::Flat });
    }
}

fn step(writer: &Writer<'_>) -> usize {
    usize::from(writer.options.indent_width.clamp(1, 32))
}

fn indentation(writer: &Writer<'_>, level: usize) -> usize {
    writer.base + level * step(writer)
}
