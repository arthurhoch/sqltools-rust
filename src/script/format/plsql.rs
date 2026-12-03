use super::{
    FormatOptions, Gap, Lexeme, Writer, declaration, expression, inline_width, is_create_modifier,
    outer_tokens, sql,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Declaration,
    Package,
    Block,
    Exception,
    If,
    Loop,
    Case,
    Compound,
}

#[derive(Clone, Copy)]
struct Frame {
    kind: FrameKind,
    level: usize,
    previous: Option<Item>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Comment,
    Statement,
    WrappedCall,
    Declaration,
    Subprogram,
    ControlFlow,
    Dml,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    Routine,
    Package,
    TypeSpec,
    Cursor,
    Trigger,
    CompoundHeading,
    CompoundTrigger,
    If,
    Loop,
    Forall,
    Case,
    Branch,
}

pub(super) fn is_unit(tokens: &[Lexeme<'_>]) -> bool {
    let mut words = tokens.iter().copied().filter(|token| !token.comment());
    let Some(first) = words.next() else {
        return false;
    };
    first.any_word(&["DECLARE", "BEGIN"])
        || first.text == "<<"
        || first.word("CREATE") && create_header(words).is_some()
}

pub(super) fn is_fragment(tokens: &[Lexeme<'_>]) -> bool {
    tokens
        .iter()
        .find(|token| !token.comment())
        .is_some_and(|first| {
            first.any_word(&[
                "IF",
                "ELSIF",
                "ELSE",
                "END",
                "EXCEPTION",
                "CASE",
                "WHEN",
                "LOOP",
                "WHILE",
                "FOR",
                "FORALL",
                "CURSOR",
                "PROCEDURE",
                "FUNCTION",
            ])
        })
        || is_unit(tokens)
        || outer_tokens(tokens).any(|index| tokens[index].text == ":=")
}

pub(super) fn format_fragment(
    tokens: &[Lexeme<'_>],
    eol: &'static str,
    base: usize,
    options: FormatOptions,
) -> Option<String> {
    let first = tokens.iter().find(|token| !token.comment())?;
    if first.any_word(&["CURSOR", "TYPE", "SUBTYPE", "PRAGMA"])
        && !outer_tokens(tokens).any(|index| tokens[index].text == ";")
    {
        return None;
    }
    format_sequence(tokens, eol, base, options, true, 0)
}

fn create_header<'a>(mut tokens: impl Iterator<Item = Lexeme<'a>>) -> Option<Header> {
    let kind = tokens.find(|token| !is_create_modifier(token.text))?;
    if kind.word("TRIGGER") {
        let mut compound = false;
        for token in tokens.take_while(|token| !token.any_word(&["BEGIN", "DECLARE", "CALL"])) {
            if compound && token.word("TRIGGER") {
                return Some(Header::CompoundHeading);
            }
            compound = token.word("COMPOUND");
        }
        Some(Header::Trigger)
    } else if kind.word("PACKAGE") {
        Some(Header::Package)
    } else if kind.any_word(&["PROCEDURE", "FUNCTION"]) {
        Some(Header::Routine)
    } else if kind.word("TYPE") {
        if tokens.next().is_some_and(|token| token.word("BODY")) {
            Some(Header::Package)
        } else {
            Some(Header::TypeSpec)
        }
    } else {
        None
    }
}

pub(super) fn format(
    tokens: &[Lexeme<'_>],
    eol: &'static str,
    base: usize,
    options: FormatOptions,
    fragment: bool,
) -> Option<String> {
    format_sequence(tokens, eol, base, options, fragment, 0)
}

fn format_sequence(
    tokens: &[Lexeme<'_>],
    eol: &'static str,
    base: usize,
    options: FormatOptions,
    fragment: bool,
    directive_depth: u8,
) -> Option<String> {
    let mut words = tokens.iter().copied().filter(|token| !token.comment());
    let first = words.next()?;
    let header = if first.word("CREATE") {
        create_header(words)
    } else {
        None
    };
    if header == Some(Header::TypeSpec) {
        return format_type_spec(tokens, eol, base, options);
    }
    let mut layout = Layout {
        writer: Writer::new(eol, base, options),
        frames: Vec::new(),
        level: 0,
        header,
        gap: Gap::Inline,
        at_boundary: true,
        closing: false,
        parentheses: 0,
        expression_cases: 0,
        cursor_query: false,
        fragment,
    };
    let mut index = 0;
    while let Some(&token) = tokens.get(index) {
        if let Some(count) = layout.compact_case_branch(&tokens[index..]) {
            index += count;
            continue;
        }
        if let Some(count) = layout.wrap_condition(&tokens[index..]) {
            index += count;
            continue;
        }
        if token.any_word(&["$IF", "$ERROR"])
            && layout.at_boundary
            && layout.header.is_none()
            && layout.parentheses == 0
        {
            let end = directive_end(tokens, index)?;
            let directive = &tokens[index..end];
            let saved_length = layout.writer.output.len();
            let previous = layout.writer.previous;
            if emit_directive(
                directive,
                &mut layout.writer,
                layout.level,
                layout.gap,
                directive_depth,
            )
            .is_none()
            {
                if directive_depth != 0 {
                    return None;
                }
                layout.writer.output.truncate(saved_length);
                layout.writer.previous = previous;
                layout.writer.verbatim(directive, layout.level, layout.gap);
            }
            layout.next_statement();
            index = end;
            continue;
        }
        let forall = layout.header == Some(Header::Forall) && layout.parentheses == 0;
        if (forall || layout.at_boundary && layout.header.is_none()) && sql::starts_dml(token) {
            let Some(end) = statement_end(tokens, index, None) else {
                return layout.finish_fragment_with(&tokens[index..]);
            };
            let gap = if forall || layout.cursor_query {
                Gap::Line
            } else {
                layout.item_gap(Item::Dml)
            };
            let written = layout.writer.output.len();
            if sql::emit(
                &tokens[index..end],
                &mut layout.writer,
                layout.level + usize::from(layout.cursor_query || forall),
                gap,
            )
            .is_none()
            {
                if !fragment {
                    return None;
                }
                // An incomplete DML clause can be rejected after a partial write.
                layout.writer.output.truncate(written);
                return layout.finish_fragment_with(&tokens[index..]);
            }
            layout.next_statement();
            index = end;
            continue;
        }
        if token.text == "("
            && layout.header == Some(Header::Loop)
            && layout.parentheses == 0
            && tokens[..index]
                .iter()
                .rev()
                .find(|token| !token.comment())
                .is_some_and(|token| token.word("IN"))
            && tokens[index + 1..]
                .iter()
                .find(|token| !token.comment())
                .is_some_and(|token| token.any_word(&["SELECT", "WITH"]))
        {
            index = layout.cursor_loop(tokens, index)?;
            continue;
        }
        if token.text == "("
            && layout.parentheses == 0
            && matches!(layout.header, Some(Header::Routine | Header::Cursor))
            && let Some(keyword) = declaration::parameter_owner(&tokens[..index])
            && let Some(count) = declaration::emit_parameters(
                &tokens[index..],
                &mut layout.writer,
                layout.level,
                !keyword.word("CURSOR"),
            )
        {
            layout.gap = Gap::Inline;
            index += count;
            continue;
        }
        if layout.at_boundary
            && token.text == "<<"
            && let Some(label) = tokens
                .get(index..index + 3)
                .filter(|label| label[2].text == ">>")
        {
            let gap = layout.item_gap(Item::Statement);
            layout.writer.push(label[0], layout.level, gap);
            layout.writer.push(label[1], layout.level, Gap::Inline);
            layout.writer.push(label[2], layout.level, Gap::Inline);
            layout.next_statement();
            index += label.len();
            continue;
        }
        if token.any_word(&["$IF", "$THEN", "$ELSIF", "$ELSE", "$END", "$ERROR"]) {
            return None;
        }
        if layout.is_opaque(token) {
            let end = if let Some(end) =
                statement_end(tokens, index, layout.frames.last().map(|frame| frame.kind))
            {
                end
            } else if fragment
                && index == 0
                && let Some(semicolon) = tokens.iter().position(|token| token.text == ";")
            {
                // The selection can start after the opening delimiter of a statement.
                index = semicolon + 1;
                layout
                    .writer
                    .verbatim(&tokens[..index], layout.level, layout.gap);
                layout.next_statement();
                continue;
            } else {
                return layout.finish_fragment_with(&tokens[index..]);
            };
            let statement = &tokens[index..end];
            let declaration_scope = layout.frames.last().is_some_and(|frame| {
                matches!(
                    frame.kind,
                    FrameKind::Declaration | FrameKind::Package | FrameKind::Compound
                )
            });
            if declaration_scope && let Some(first) = declaration::Scalar::parse(statement) {
                let mut group = vec![first];
                let mut pos = end;
                while let Some(&next) = tokens.get(pos)
                    && layout.is_opaque(next)
                    && next.leading.bytes().filter(|&byte| byte == b'\n').count() < 2
                {
                    let Some(next_end) =
                        statement_end(tokens, pos, layout.frames.last().map(|frame| frame.kind))
                    else {
                        break;
                    };
                    let Some(scalar) = declaration::Scalar::parse(&tokens[pos..next_end]) else {
                        break;
                    };
                    group.push(scalar);
                    pos = next_end;
                }
                let gap = layout.item_gap(Item::Statement);
                declaration::emit_scalars(&group, &mut layout.writer, layout.level, gap);
                layout.next_statement();
                index = pos;
                continue;
            }
            let type_declaration = declaration_scope && token.word("TYPE");
            let gap = layout.item_gap(if type_declaration {
                Item::Declaration
            } else {
                Item::Statement
            });
            let declaration = type_declaration
                && declaration::emit_type(statement, &mut layout.writer, layout.level, gap);
            if declaration_scope && statement.iter().any(|token| token.text.starts_with("--")) {
                for (index, &token) in statement.iter().enumerate() {
                    layout.writer.push(
                        token,
                        layout.level,
                        if index == 0 {
                            gap
                        } else if token.text.starts_with("--") {
                            Gap::OneLine
                        } else {
                            Gap::Flat
                        },
                    );
                }
            } else if declaration {
                // The declaration emitter already wrote the entire statement.
            } else if let Some(rendered) =
                expression::emit_statement(statement, &mut layout.writer, layout.level, gap)
            {
                if rendered == expression::StatementLayout::WrappedCall
                    && let Some(frame) = layout.frames.last_mut()
                {
                    frame.previous = Some(Item::WrappedCall);
                }
            } else {
                if directive_depth != 0
                    && !token.any_word(&[
                        "NULL",
                        "COMMIT",
                        "ROLLBACK",
                        "SAVEPOINT",
                        "OPEN",
                        "FETCH",
                        "CLOSE",
                        "RAISE",
                        "EXIT",
                        "CONTINUE",
                        "GOTO",
                        "EXECUTE",
                    ])
                {
                    return None;
                }
                layout.writer.verbatim(statement, layout.level, gap);
            }
            layout.next_statement();
            index = end;
            continue;
        }
        let next = tokens[index + 1..]
            .iter()
            .copied()
            .find(|next| !next.comment());
        layout.token(token, next)?;
        index += 1;
    }
    if !fragment
        && (layout.parentheses != 0 || layout.expression_cases != 0 || !layout.frames.is_empty())
    {
        return None;
    }
    Some(layout.writer.finish())
}

struct Layout<'a> {
    writer: Writer<'a>,
    frames: Vec<Frame>,
    level: usize,
    header: Option<Header>,
    gap: Gap,
    at_boundary: bool,
    closing: bool,
    parentheses: usize,
    expression_cases: usize,
    cursor_query: bool,
    fragment: bool,
}

impl<'a> Layout<'a> {
    fn finish_fragment_with(mut self, tokens: &[Lexeme<'a>]) -> Option<String> {
        if !self.fragment {
            return None;
        }
        for token in tokens {
            self.writer.output.push_str(token.leading);
            self.writer.output.push_str(token.text);
        }
        Some(self.writer.finish())
    }

    fn wrap_condition(&mut self, tokens: &[Lexeme<'a>]) -> Option<usize> {
        let previous = self.writer.previous?;
        let closer = match self.header {
            Some(Header::If | Header::Branch) if previous.any_word(&["IF", "ELSIF"]) => "THEN",
            Some(Header::Loop) if previous.word("WHILE") => "LOOP",
            _ => return None,
        };
        let end = outer_tokens(tokens).find(|&index| tokens[index].word(closer))?;
        if end == 0 || !expression::emit_condition(&tokens[..end], &mut self.writer, self.level) {
            return None;
        }
        self.gap = Gap::OneLine;
        Some(end)
    }

    fn compact_case_branch(&mut self, tokens: &[Lexeme<'a>]) -> Option<usize> {
        let frame = self.frames.last_mut()?;
        if frame.kind != FrameKind::Case
            || !(self.at_boundary || self.header == Some(Header::Case))
            || !tokens.first()?.any_word(&["WHEN", "ELSE"])
        {
            return None;
        }
        let end = outer_tokens(tokens)
            .skip(1)
            .find(|&index| tokens[index].any_word(&["WHEN", "ELSE", "END"]))?;
        let branch = &tokens[..end];
        if branch.last()?.text != ";"
            || inline_width(branch) > 40
            || branch[0].word("WHEN") && !branch.iter().any(|token| token.word("THEN"))
            || branch.iter().any(|token| {
                token.comment()
                    || token.any_word(&["CASE", "IF", "LOOP", "BEGIN", "DECLARE", "FORALL"])
                    || sql::starts_dml(*token)
            })
        {
            return None;
        }
        self.level = frame.level + 1;
        frame.previous = None;
        self.writer.push(branch[0], self.level, Gap::OneLine);
        for &token in &branch[1..] {
            self.writer.push(token, self.level, Gap::Flat);
        }
        self.next_statement();
        Some(end)
    }

    fn item_gap(&mut self, current: Item) -> Gap {
        let Some(frame) = self.frames.last_mut() else {
            return self.gap;
        };
        let options = self.writer.options.plsql;
        let previous = frame.previous.replace(current);
        let Some(previous) = previous else {
            return if frame.kind == FrameKind::Package && options.blank_after_unit_header {
                Gap::BlankLine
            } else {
                self.gap
            };
        };
        let closed_statement = self.writer.previous.is_some_and(|token| token.text == ";");
        let separate = if current == Item::Comment {
            options.blank_before_comments && closed_statement && previous != Item::WrappedCall
                || options.separate_declarations && previous == Item::Declaration
        } else if previous == Item::Comment {
            false
        } else {
            options.separate_declarations && previous == Item::Declaration
                || options.separate_subprograms
                    && (current == Item::Subprogram || previous == Item::Subprogram)
                || options.separate_control_flow
                    && (current == Item::ControlFlow || previous == Item::ControlFlow)
                || options.separate_dml && (current == Item::Dml || previous == Item::Dml)
        };
        if separate {
            Gap::BlankLine
        } else {
            Gap::OneLine
        }
    }

    fn is_opaque(&self, token: Lexeme<'_>) -> bool {
        self.at_boundary
            && self.header.is_none()
            && self.parentheses == 0
            && !token.comment()
            && !matches!(token.text, "/" | "<<")
            && !token.any_word(&[
                "DECLARE",
                "BEGIN",
                "EXCEPTION",
                "END",
                "IF",
                "ELSE",
                "ELSIF",
                "FOR",
                "FORALL",
                "WHILE",
                "LOOP",
                "CASE",
                "WHEN",
                "PROCEDURE",
                "CURSOR",
                "FUNCTION",
                "MEMBER",
                "STATIC",
                "MAP",
                "ORDER",
                "CONSTRUCTOR",
                "OVERRIDING",
                "BEFORE",
                "AFTER",
                "INSTEAD",
            ])
    }

    fn token(&mut self, mut token: Lexeme<'a>, next: Option<Lexeme<'a>>) -> Option<()> {
        if token.comment() {
            // Oracle hint comments belong to the DML statement. Embedded DML is emitted separately.
            let gap = if self.at_boundary && !self.cursor_query && self.header.is_none() {
                self.item_gap(Item::Comment)
            } else if token.text.starts_with("--") || self.at_boundary {
                Gap::Line
            } else {
                self.gap
            };
            self.writer
                .push(token, self.level + usize::from(self.cursor_query), gap);
            self.gap = if token.text.starts_with("--") || self.at_boundary {
                Gap::Line
            } else {
                Gap::KeepLine
            };
            return Some(());
        }
        if self.parentheses == 0 && !self.closing && self.transition(token, next)? {
            return Some(());
        }
        if self.at_boundary
            && self.header.is_none()
            && token.any_word(&[
                "MEMBER",
                "STATIC",
                "MAP",
                "ORDER",
                "CONSTRUCTOR",
                "OVERRIDING",
            ])
        {
            let gap = self.item_gap(Item::Subprogram);
            self.start_header(token, Header::Routine, gap);
            return Some(());
        }
        if token.text == "/" && self.at_boundary && self.frames.is_empty() {
            self.writer.push(token, 0, Gap::Line);
            self.next_statement();
            return Some(());
        }
        match token.text {
            "(" => self.parentheses += 1,
            ")" => self.parentheses = self.parentheses.checked_sub(1)?,
            _ => {}
        }
        let previous = self.writer.previous;
        let mut gap = self.gap;
        if self.header == Some(Header::Trigger) {
            if token.text == "(" && previous.is_some_and(|token| token.word("WHEN")) {
                gap = Gap::Pad(0);
            } else if self.parentheses > 0
                && previous.is_some_and(|token| matches!(token.text, "(" | "."))
            {
                gap = Gap::Pad(1);
            }
        } else if matches!(
            self.header,
            Some(Header::If | Header::Loop | Header::Branch)
        ) && token.text == "("
            && previous.is_some_and(|token| {
                token.kind == super::TokenKind::Word
                    && !token.any_word(&["AND", "OR", "NOT", "IN", "IF", "ELSIF", "WHEN", "WHILE"])
            })
        {
            token.leading = "";
        }
        self.writer.push(token, self.level, gap);
        if token.text == ";" && self.parentheses == 0 {
            self.next_statement();
        } else {
            self.at_boundary &= token.any_word(&[
                "MEMBER",
                "STATIC",
                "MAP",
                "ORDER",
                "CONSTRUCTOR",
                "OVERRIDING",
            ]);
            self.gap = Gap::KeepLine;
        }
        Some(())
    }

    fn transition(&mut self, token: Lexeme<'a>, next: Option<Lexeme<'a>>) -> Option<bool> {
        if self.expression_cases != 0 {
            if token.word("CASE") {
                self.expression_cases += 1;
            }
            if token.word("END") {
                self.expression_cases -= 1;
            }
            return Some(false);
        }
        let frame = self.frames.last().copied();
        if token.word("DECLARE") && (self.at_boundary || self.header == Some(Header::Trigger)) {
            let gap = self.item_gap(Item::ControlFlow);
            self.open(token, FrameKind::Declaration, gap);
        } else if token.word("BEGIN") && (self.at_boundary || self.header == Some(Header::Trigger))
        {
            let gap = if let Some(frame) = frame
                .filter(|frame| matches!(frame.kind, FrameKind::Declaration | FrameKind::Package))
            {
                self.frames.pop();
                self.level = frame.level;
                if frame.kind == FrameKind::Package {
                    Gap::BlankLine
                } else {
                    Gap::OneLine
                }
            } else {
                self.item_gap(Item::ControlFlow)
            };
            self.open(token, FrameKind::Block, gap);
        } else if self.at_boundary
            && token.word("EXCEPTION")
            && (frame.is_some_and(|frame| frame.kind == FrameKind::Block)
                || self.fragment && frame.is_none())
        {
            self.level = self.frames.pop().map_or(0, |frame| frame.level);
            self.open(token, FrameKind::Exception, Gap::Line);
        } else if self.at_boundary && token.word("IF") {
            let gap = self.item_gap(Item::ControlFlow);
            self.start_header(token, Header::If, gap);
        } else if self.at_boundary && token.any_word(&["WHILE", "FOR"]) {
            let gap = self.item_gap(Item::ControlFlow);
            self.start_header(token, Header::Loop, gap);
        } else if self.at_boundary && token.word("FORALL") {
            let gap = self.item_gap(Item::Dml);
            self.start_header(token, Header::Forall, gap);
        } else if token.word("LOOP") && (self.header == Some(Header::Loop) || self.at_boundary) {
            let gap = if self.at_boundary {
                self.item_gap(Item::ControlFlow)
            } else {
                self.gap
            };
            self.open(token, FrameKind::Loop, gap);
        } else if self.at_boundary && token.any_word(&["PROCEDURE", "FUNCTION"]) {
            let gap = self.item_gap(Item::Subprogram);
            self.start_header(token, Header::Routine, gap);
        } else if self.at_boundary && token.word("CURSOR") {
            let gap = self.item_gap(Item::Declaration);
            self.start_header(token, Header::Cursor, gap);
        } else if self.header == Some(Header::Cursor) && token.word("IS") {
            self.writer.push(token, self.level, Gap::Inline);
            self.next_statement();
            self.cursor_query = true;
        } else if matches!(self.header, Some(Header::Routine | Header::Package))
            && token.any_word(&["IS", "AS"])
        {
            if token.word("AS") && next.is_some_and(|next| next.word("RESULT")) {
                return Some(false);
            }
            if next.is_some_and(|next| next.any_word(&["LANGUAGE", "EXTERNAL"])) {
                self.header = None;
                return Some(false);
            }
            let kind = if self.header == Some(Header::Package) {
                FrameKind::Package
            } else {
                FrameKind::Declaration
            };
            self.open(token, kind, Gap::Inline);
        } else if self.header == Some(Header::CompoundHeading)
            && token.word("COMPOUND")
            && next.is_some_and(|next| next.word("TRIGGER"))
        {
            self.writer.push(token, self.level, Gap::Line);
            self.header = Some(Header::CompoundTrigger);
            self.at_boundary = false;
            self.gap = Gap::Inline;
        } else if self.header == Some(Header::CompoundTrigger) && token.word("TRIGGER") {
            self.open(token, FrameKind::Compound, self.gap);
        } else if self.header == Some(Header::Trigger)
            && token.any_word(&["BEFORE", "AFTER", "INSTEAD", "ON", "FOR", "WHEN"])
        {
            self.writer.push(token, self.level + 1, Gap::Line);
            self.at_boundary = false;
            self.gap = Gap::KeepLine;
        } else if self.at_boundary
            && frame.is_some_and(|frame| frame.kind == FrameKind::Compound)
            && token.any_word(&["BEFORE", "AFTER", "INSTEAD"])
        {
            let gap = self.item_gap(Item::Subprogram);
            self.start_header(token, Header::Routine, gap);
        } else if self.at_boundary && token.word("CASE") {
            let gap = self.item_gap(Item::ControlFlow);
            self.open(token, FrameKind::Case, gap);
            self.header = Some(Header::Case);
            self.at_boundary = false;
            self.gap = Gap::KeepLine;
        } else if token.word("CASE") {
            self.expression_cases = 1;
            return Some(false);
        } else if token.word("WHEN")
            && (self.at_boundary || self.header == Some(Header::Case))
            && (frame
                .is_some_and(|frame| matches!(frame.kind, FrameKind::Exception | FrameKind::Case))
                || self.fragment && frame.is_none())
        {
            self.level = frame.map_or(0, |frame| frame.level + 1);
            if let Some(frame) = self.frames.last_mut() {
                frame.previous = None;
            }
            self.start_header(token, Header::Branch, Gap::Line);
        } else if self.at_boundary
            && token.any_word(&["ELSE", "ELSIF"])
            && (frame.is_some_and(|frame| matches!(frame.kind, FrameKind::If | FrameKind::Case))
                || self.fragment && frame.is_none())
        {
            self.level = frame.map_or(0, |frame| {
                frame.level + usize::from(frame.kind == FrameKind::Case)
            });
            if let Some(frame) = self.frames.last_mut() {
                frame.previous = None;
            }
            if token.word("ELSIF") {
                self.start_header(token, Header::Branch, Gap::Line);
            } else {
                self.writer.push(token, self.level, Gap::Line);
                self.level += 1;
                self.next_statement();
            }
        } else if token.word("THEN") && matches!(self.header, Some(Header::If | Header::Branch)) {
            if self.header == Some(Header::If) {
                self.open(token, FrameKind::If, self.gap);
            } else {
                self.writer.push(token, self.level, self.gap);
                self.level += 1;
                self.next_statement();
            }
        } else if self.at_boundary && token.word("END") {
            let frame = self.frames.pop();
            if let Some(frame) = frame {
                let qualifier = match frame.kind {
                    FrameKind::If => "IF",
                    FrameKind::Case => "CASE",
                    FrameKind::Loop => "LOOP",
                    _ => "",
                };
                if !qualifier.is_empty()
                    && !(next.is_some_and(|next| next.word(qualifier))
                        || self.fragment && next.is_none())
                {
                    return None;
                }
            } else if !self.fragment {
                return None;
            }
            self.level = frame.map_or(0, |frame| frame.level);
            let gap = if frame.is_some_and(|frame| frame.kind == FrameKind::Package)
                && self.writer.options.plsql.blank_after_unit_header
            {
                Gap::BlankLine
            } else {
                Gap::OneLine
            };
            self.writer.push(token, self.level, gap);
            self.closing = true;
            self.at_boundary = false;
            self.gap = Gap::Inline;
        } else {
            return Some(false);
        }
        Some(true)
    }

    fn open(&mut self, token: Lexeme<'a>, kind: FrameKind, gap: Gap) {
        self.writer.push(token, self.level, gap);
        self.frames.push(Frame {
            kind,
            level: self.level,
            previous: None,
        });
        self.level += 1;
        self.next_statement();
    }

    fn cursor_loop(&mut self, tokens: &[Lexeme<'a>], index: usize) -> Option<usize> {
        let body = &tokens[index + 1..];
        let closing = outer_tokens(body).find(|&index| body[index].text == ")")?;
        let query = &body[..closing];
        let compact = self.writer.options.compact_selects
            && sql::short_query(body)
            && !outer_tokens(query).any(|index| query[index].any_word(&["WHERE", "JOIN"]));
        let gap = if compact { Gap::Inline } else { Gap::Line };
        self.writer.push(tokens[index], self.level, self.gap);
        let start = query.iter().position(|token| !token.comment())?;
        for &comment in &query[..start] {
            self.writer.push(comment, self.level + 1, Gap::OneLine);
        }
        sql::emit(&query[start..], &mut self.writer, self.level + 1, gap)?;
        self.writer.push(body[closing], self.level, gap);
        self.gap = Gap::Inline;
        Some(index + closing + 2)
    }

    fn start_header(&mut self, token: Lexeme<'a>, header: Header, gap: Gap) {
        self.writer.push(token, self.level, gap);
        self.header = Some(header);
        self.at_boundary = false;
        self.gap = Gap::KeepLine;
    }

    fn next_statement(&mut self) {
        self.header = None;
        self.cursor_query = false;
        self.closing = false;
        self.at_boundary = true;
        self.gap = Gap::Line;
    }
}

fn statement_end(tokens: &[Lexeme<'_>], start: usize, frame: Option<FrameKind>) -> Option<usize> {
    let mut parentheses = 0_usize;
    let mut cases = 0_usize;
    let mut index = start;
    while let Some(&token) = tokens.get(index) {
        if token.any_word(&["$IF", "$ERROR"]) {
            index = directive_end(tokens, index)?;
            continue;
        }
        if let Some(frame) = frame {
            if token.word("CASE") {
                cases += 1;
            } else if token.word("END") && cases > 0 {
                cases -= 1;
            } else if index > start
                && parentheses == 0
                && cases == 0
                && token.leading.contains('\n')
            {
                let resumes = token.word("END")
                    || match frame {
                        FrameKind::Declaration | FrameKind::Package => token.word("BEGIN"),
                        FrameKind::Block => token.word("EXCEPTION"),
                        FrameKind::If => token.any_word(&["ELSE", "ELSIF"]),
                        _ => false,
                    };
                if resumes {
                    return Some(index);
                }
            }
        }
        match token.text {
            "(" => parentheses += 1,
            ")" => parentheses = parentheses.checked_sub(1)?,
            ";" if parentheses == 0 => return Some(index + 1),
            _ => {}
        }
        index += 1;
    }
    (parentheses == 0).then_some(tokens.len())
}

fn directive_end(tokens: &[Lexeme<'_>], start: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for (index, &token) in tokens.iter().enumerate().skip(start) {
        if token.any_word(&["$IF", "$ERROR"]) {
            depth += 1;
        } else if token.word("$END") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                let end = index + 1;
                return Some(
                    end + usize::from(tokens.get(end).is_some_and(|comment| {
                        comment.comment() && !comment.leading.contains('\n')
                    })),
                );
            }
        }
    }
    None
}

fn emit_directive<'a>(
    tokens: &[Lexeme<'a>],
    writer: &mut Writer<'a>,
    level: usize,
    first_gap: Gap,
    depth: u8,
) -> Option<()> {
    let (&first, _) = tokens.split_first()?;
    let close = tokens
        .last()
        .filter(|token| token.word("$END"))
        .map_or(tokens.len().checked_sub(2)?, |_| tokens.len() - 1);
    if depth == 32 || !tokens[close].word("$END") {
        return None;
    }
    if first.word("$ERROR") {
        if close < 2 || tokens[..close].iter().any(|token| token.comment()) {
            return None;
        }
        writer.push(first, level, first_gap);
        for &token in &tokens[1..=close] {
            writer.push(token, level, Gap::Flat);
        }
        if let Some(&comment) = tokens.get(close + 1) {
            writer.push(comment, level, Gap::OneLine);
        }
        return Some(());
    }

    let mut start = 0;
    let mut has_else = false;
    while start < close {
        let head = tokens[start];
        let header_end = if head.word("$ELSE") && !has_else {
            has_else = true;
            start + 1
        } else if head.any_word(&["$IF", "$ELSIF"]) && !has_else {
            let offset = tokens[start + 1..close].iter().position(|token| {
                token.any_word(&["$THEN", "$ELSE", "$ELSIF", "$IF", "$ERROR", "$END"])
            })?;
            let then = start + 1 + offset;
            if offset == 0
                || !tokens[then].word("$THEN")
                || tokens[start..then].iter().any(|token| token.comment())
            {
                return None;
            }
            then + 1
        } else {
            return None;
        };
        writer.push(
            head,
            level,
            if start == 0 { first_gap } else { Gap::OneLine },
        );
        for &token in &tokens[start + 1..header_end] {
            writer.push(token, level, Gap::Flat);
        }
        let mut stop = header_end;
        while stop < close {
            if tokens[stop].any_word(&["$IF", "$ERROR"]) {
                stop = directive_end(&tokens[..close], stop)?;
            } else if tokens[stop].any_word(&["$ELSE", "$ELSIF"]) {
                break;
            } else {
                stop += 1;
            }
        }
        let body = &tokens[header_end..stop];
        if let Some((&first, _)) = body.split_first() {
            let base =
                writer.base + (level + 1) * usize::from(writer.options.indent_width.clamp(1, 32));
            let formatted =
                format_sequence(body, writer.eol, base, writer.options, false, depth + 1)?;
            writer.push(first, level + 1, Gap::OneLine);
            writer.output.push_str(formatted.strip_prefix(first.text)?);
            writer.previous = body.last().copied();
        }
        start = stop;
    }
    writer.push(tokens[close], level, Gap::OneLine);
    if let Some(&comment) = tokens.get(close + 1) {
        writer.push(comment, level, Gap::Flat);
    }
    Some(())
}

fn format_type_spec(
    tokens: &[Lexeme<'_>],
    eol: &'static str,
    base: usize,
    options: FormatOptions,
) -> Option<String> {
    let opening = outer_tokens(tokens).find(|&index| tokens[index].text == "(")?;
    if !tokens[..opening]
        .iter()
        .any(|token| token.any_word(&["OBJECT", "UNDER"]))
    {
        return None;
    }
    let closing = outer_tokens(&tokens[opening + 1..])
        .map(|index| opening + 1 + index)
        .find(|&index| tokens[index].text == ")")?;
    let mut writer = Writer::new(eol, base, options);
    for &token in &tokens[..=opening] {
        writer.push(token, 0, Gap::KeepLine);
    }
    let members = super::comma_items(tokens, opening + 1..closing);
    let mut previous_method = None;
    for member in members {
        let values = &tokens[member.clone()];
        let first = values.iter().position(|token| !token.comment());
        let method = first.is_some_and(|index| {
            values[index].any_word(&[
                "MEMBER",
                "STATIC",
                "MAP",
                "ORDER",
                "CONSTRUCTOR",
                "OVERRIDING",
            ])
        });
        let mut gap = if (previous_method.is_none() && options.plsql.blank_after_unit_header)
            || previous_method == Some(false) && method && options.plsql.separate_declarations
        {
            Gap::BlankLine
        } else {
            Gap::OneLine
        };
        let mut index = 0;
        while let Some(&token) = values.get(index) {
            if method
                && token.text == "("
                && declaration::parameter_owner(&values[..index]).is_some()
                && let Some(count) =
                    declaration::emit_parameters(&values[index..], &mut writer, 1, true)
            {
                index += count;
                continue;
            }
            let token_gap = if index == 0 || first.is_some_and(|first| index <= first) {
                gap
            } else if !method && token.text == "(" {
                Gap::Pad(1)
            } else {
                Gap::Flat
            };
            writer.push(token, 1, token_gap);
            gap = Gap::OneLine;
            index += 1;
        }
        if member.end < closing {
            writer.push(tokens[member.end], 1, Gap::Flat);
        }
        previous_method = Some(method);
    }
    let gap = if options.plsql.blank_after_unit_header && previous_method.is_some() {
        Gap::BlankLine
    } else {
        Gap::OneLine
    };
    writer.push(tokens[closing], 0, gap);
    for &token in &tokens[closing + 1..] {
        writer.push(token, 0, Gap::KeepLine);
    }
    Some(writer.finish())
}
