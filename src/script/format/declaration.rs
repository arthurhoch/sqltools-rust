use super::{Gap, Lexeme, TokenKind, Writer, comma_items, inline_width, outer_tokens};

pub(super) struct Scalar<'a> {
    name: Lexeme<'a>,
    constant: Option<Lexeme<'a>>,
    data_type: &'a [Lexeme<'a>],
    default: &'a [Lexeme<'a>],
    terminator: Lexeme<'a>,
}

impl<'a> Scalar<'a> {
    pub(super) fn parse(tokens: &'a [Lexeme<'a>]) -> Option<Self> {
        let (&terminator, declaration) = tokens.split_last()?;
        let (&name, rest) = declaration.split_first()?;
        if terminator.text != ";"
            || !matches!(name.kind, TokenKind::Word | TokenKind::Identifier)
            || name.any_word(&["TYPE", "SUBTYPE"])
            || rest.iter().any(|token| token.text.starts_with("--"))
        {
            return None;
        }
        let constant = rest.first().copied().filter(|token| token.word("CONSTANT"));
        let rest = &rest[usize::from(constant.is_some())..];
        let separator = outer_tokens(rest)
            .find(|&index| rest[index].text == ":=" || rest[index].word("DEFAULT"))
            .unwrap_or(rest.len());
        let (data_type, default) = rest.split_at(separator);
        if !data_type
            .iter()
            .find(|token| !token.comment())
            .is_some_and(|token| matches!(token.kind, TokenKind::Word | TokenKind::Identifier))
            || default.len() == 1
        {
            return None;
        }
        Some(Self {
            name,
            constant,
            data_type,
            default,
            terminator,
        })
    }
}

pub(super) fn emit_scalars<'a>(
    group: &[Scalar<'a>],
    writer: &mut Writer<'a>,
    level: usize,
    first_gap: Gap,
) {
    let name_width = group
        .iter()
        .map(|declaration| declaration.name.text.chars().count())
        .max()
        .unwrap_or(0);
    let constant_width = group
        .iter()
        .filter_map(|declaration| declaration.constant.map(|token| token.text.chars().count()))
        .max();
    let type_width = group
        .iter()
        .map(|declaration| inline_width(declaration.data_type))
        .max()
        .unwrap_or(0);
    for (index, declaration) in group.iter().enumerate() {
        let name = declaration.name;
        writer.push(
            name,
            level,
            if index == 0 { first_gap } else { Gap::OneLine },
        );
        let name_padding = name_width - name.text.chars().count() + 1;
        let type_padding = match (declaration.constant, constant_width) {
            (Some(constant), Some(width)) => {
                push_padded(writer, constant, level, name_padding);
                width - constant.text.chars().count() + 1
            }
            (None, Some(width)) => name_padding + width + 1,
            _ => name_padding,
        };
        let [first, tail @ ..] = declaration.data_type else {
            continue;
        };
        push_padded(writer, *first, level, type_padding);
        for &token in tail {
            writer.push(token, level, Gap::Flat);
        }
        if let [assign, value @ ..] = declaration.default {
            push_padded(
                writer,
                *assign,
                level,
                type_width - inline_width(declaration.data_type) + 1,
            );
            for &token in value {
                writer.push(token, level, Gap::Flat);
            }
        }
        writer.push(declaration.terminator, level, Gap::Flat);
    }
}

fn push_padded<'a>(writer: &mut Writer<'a>, mut token: Lexeme<'a>, level: usize, spaces: usize) {
    token.leading = "";
    writer.push(token, level, Gap::Pad(spaces));
}

pub(super) fn emit_type<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    level: usize,
    first_gap: Gap,
) -> bool {
    let [keyword, _, is, shape, ..] = tokens else {
        return false;
    };
    if !keyword.word("TYPE") || !is.word("IS") {
        return false;
    }
    if shape.any_word(&["TABLE", "VARRAY", "VARYING"]) {
        if tokens.iter().any(|token| token.comment())
            || inline_width(tokens) > usize::from(writer.options.line_width)
        {
            return false;
        }
        writer.push(tokens[0], level, first_gap);
        for &token in &tokens[1..] {
            writer.push(token, level, Gap::Inline);
        }
        return true;
    }
    if !shape.word("RECORD") || !tokens.get(4).is_some_and(|token| token.text == "(") {
        return false;
    }
    let opening = 4;
    let Some(closing) = outer_tokens(&tokens[opening + 1..])
        .map(|index| opening + 1 + index)
        .find(|&index| tokens[index].text == ")")
    else {
        return false;
    };
    let fields: Vec<_> = comma_items(tokens, opening + 1..closing)
        .into_iter()
        .filter_map(|field| {
            let mut words = field.filter(|&index| !tokens[index].comment());
            let name = words.next()?;
            let data_type = words.next().filter(|&index| name + 1 == index);
            Some((name, data_type, tokens[name].text.chars().count()))
        })
        .collect();
    let max_width = fields.iter().map(|&(_, _, width)| width).max().unwrap_or(0);
    let mut names = fields.iter().map(|&(name, _, _)| name).peekable();
    let mut types = fields
        .iter()
        .filter_map(|&(_, data_type, width)| Some((data_type?, width)))
        .peekable();
    for (index, &token) in tokens.iter().enumerate() {
        let inside = index > opening && index < closing;
        let depth = level + usize::from(inside);
        let gap = if index == 0 {
            first_gap
        } else if index == opening {
            Gap::Pad(1)
        } else if index == closing
            || inside && (token.comment() || names.next_if_eq(&index).is_some())
        {
            Gap::Line
        } else if let Some((_, width)) = types.next_if(|&(data_type, _)| data_type == index) {
            Gap::Pad(max_width - width + 1)
        } else {
            Gap::Inline
        };
        writer.push(token, depth, gap);
    }
    true
}

pub(super) fn parameter_owner<'a>(heading: &[Lexeme<'a>]) -> Option<Lexeme<'a>> {
    let mut preceding = heading.iter().rev().copied();
    let mut name = preceding.next()?;
    while matches!(name.kind, TokenKind::Word | TokenKind::Identifier) {
        let previous = preceding.next()?;
        if previous.any_word(&["FUNCTION", "PROCEDURE", "CURSOR"]) {
            return Some(previous);
        }
        if previous.text != "." {
            return None;
        }
        name = preceding.next()?;
    }
    None
}

pub(super) fn emit_parameters<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    level: usize,
    space_before: bool,
) -> Option<usize> {
    let closing = outer_tokens(&tokens[1..])
        .map(|index| index + 1)
        .find(|&index| tokens[index].text == ")")?;
    let values = &tokens[1..closing];
    if values.iter().any(|token| token.comment()) {
        return None;
    }

    let parameters = comma_items(tokens, 1..closing);
    writer.push(tokens[0], level, Gap::Pad(usize::from(space_before)));
    let tail = &tokens[closing + 1..];
    let tail_end = outer_tokens(tail)
        .find(|&index| {
            matches!(tail[index].text, ";" | "," | ")")
                || tail[index].word("IS")
                || tail[index].word("AS")
                    && !tail
                        .get(index + 1)
                        .is_some_and(|token| token.word("RESULT"))
        })
        .unwrap_or(tail.len());
    let wrapped = parameters.len() > 1
        && writer.options.line_width > 0
        && writer.visual_column() + inline_width(values) + inline_width(&tail[..tail_end]) + 2
            > usize::from(writer.options.line_width);
    if !wrapped {
        for &token in &tokens[1..=closing] {
            writer.push(token, level, Gap::Inline);
        }
        return Some(closing + 1);
    }

    let column = writer.column();
    let continuation = if writer.output.contains('\n') {
        column.saturating_sub(writer.base)
    } else {
        column
    };
    let mut names = Vec::with_capacity(parameters.len());
    let mut modes = Vec::with_capacity(parameters.len());
    for parameter in &parameters {
        let mode_start = parameter.start + 1;
        if mode_start == parameter.end {
            continue;
        }
        let mode_length = tokens[mode_start..parameter.end]
            .iter()
            .take_while(|token| token.any_word(&["IN", "OUT", "NOCOPY"]))
            .count();
        let name_width = tokens[parameter.start].text.chars().count();
        names.push((mode_start, name_width));
        if mode_length > 0 && mode_start + mode_length < parameter.end {
            let type_start = mode_start + mode_length;
            let mode_width = inline_width(&tokens[mode_start..type_start]);
            modes.push((type_start, mode_width));
        }
    }
    let name_width = names.iter().map(|&(_, width)| width).max().unwrap_or(0);
    let mode_width = modes.iter().map(|&(_, width)| width).max().unwrap_or(0);
    let mut names = names.into_iter().peekable();
    let mut modes = modes.into_iter().peekable();
    let mut rows = parameters.into_iter().skip(1).peekable();
    for (index, &token) in tokens.iter().enumerate().take(closing + 1).skip(1) {
        let gap = if rows.next_if(|parameter| parameter.start == index).is_some() {
            Gap::LineAt(continuation)
        } else if let Some((_, width)) = names.next_if(|&(start, _)| start == index) {
            Gap::Pad(name_width - width + 1)
        } else if let Some((_, width)) = modes.next_if(|&(start, _)| start == index) {
            Gap::Pad(mode_width - width + 1)
        } else {
            Gap::Inline
        };
        writer.push(token, level, gap);
    }
    Some(closing + 1)
}
