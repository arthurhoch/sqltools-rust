use super::{FormatOptions, Gap, Lexeme, Writer, is_create_modifier, sql};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Declaration,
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    Routine,
    Cursor,
    Trigger,
    CompoundTrigger,
    If,
    Loop,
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
                "CASE",
                "WHEN",
                "LOOP",
                "WHILE",
                "FOR",
                "PROCEDURE",
                "FUNCTION",
            ])
        })
        || is_unit(tokens)
}

fn create_header<'a>(mut tokens: impl Iterator<Item = Lexeme<'a>>) -> Option<Header> {
    let kind = tokens.find(|token| !is_create_modifier(token.text))?;
    if kind.word("TRIGGER") {
        Some(Header::Trigger)
    } else if kind.any_word(&["PROCEDURE", "FUNCTION", "PACKAGE"])
        || kind.word("TYPE") && tokens.next().is_some_and(|token| token.word("BODY"))
    {
        Some(Header::Routine)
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
    let mut words = tokens.iter().copied().filter(|token| !token.comment());
    let first = words.next()?;
    if tokens
        .iter()
        .any(|token| token.any_word(&["$IF", "$THEN", "$ELSIF", "$ELSE", "$END", "$ERROR"]))
    {
        return None;
    }
    let header = if first.word("CREATE") {
        create_header(words)
    } else {
        None
    };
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
        if layout.at_boundary && layout.header.is_none() && sql::starts_dml(token) {
            let end = statement_end(tokens, index)?;
            sql::emit(
                &tokens[index..end],
                &mut layout.writer,
                layout.level + usize::from(layout.cursor_query),
                layout.gap,
            )?;
            layout.next_statement();
            index = end;
            continue;
        }
        if layout.at_boundary
            && token.text == "<<"
            && let Some(label) = tokens
                .get(index..index + 3)
                .filter(|label| label[2].text == ">>")
        {
            layout.writer.push(label[0], layout.level, Gap::Line);
            layout.writer.push(label[1], layout.level, Gap::Inline);
            layout.writer.push(label[2], layout.level, Gap::Inline);
            layout.next_statement();
            index += label.len();
            continue;
        }
        if layout.is_opaque(token) {
            let end = statement_end(tokens, index)?;
            layout
                .writer
                .verbatim(&tokens[index..end], layout.level, layout.gap);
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
    if layout.parentheses != 0
        || layout.expression_cases != 0
        || !fragment && !layout.frames.is_empty()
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

    fn token(&mut self, token: Lexeme<'a>, next: Option<Lexeme<'a>>) -> Option<()> {
        if token.comment() {
            // Oracle hint comments belong to the DML statement. Embedded DML is emitted separately.
            let gap = if token.text.starts_with("--") || self.at_boundary {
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
        self.writer.push(token, self.level, self.gap);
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
        if self.at_boundary && token.word("DECLARE") {
            self.open(token, FrameKind::Declaration, Gap::Line);
        } else if token.word("BEGIN") && (self.at_boundary || self.header == Some(Header::Trigger))
        {
            if let Some(frame) = frame.filter(|frame| frame.kind == FrameKind::Declaration) {
                self.frames.pop();
                self.level = frame.level;
            }
            self.open(token, FrameKind::Block, Gap::Line);
        } else if self.at_boundary
            && token.word("EXCEPTION")
            && frame.is_some_and(|frame| frame.kind == FrameKind::Block)
        {
            let frame = self.frames.pop()?;
            self.level = frame.level;
            self.open(token, FrameKind::Exception, Gap::Line);
        } else if self.at_boundary && token.word("IF") {
            self.start_header(token, Header::If, Gap::Line);
        } else if self.at_boundary && token.any_word(&["WHILE", "FOR"]) {
            self.start_header(token, Header::Loop, Gap::Line);
        } else if token.word("LOOP") && (self.header == Some(Header::Loop) || self.at_boundary) {
            self.open(token, FrameKind::Loop, self.gap);
        } else if self.at_boundary && token.any_word(&["PROCEDURE", "FUNCTION"]) {
            self.start_header(token, Header::Routine, self.gap);
        } else if self.at_boundary && token.word("CURSOR") {
            self.start_header(token, Header::Cursor, self.gap);
        } else if self.header == Some(Header::Cursor) && token.word("IS") {
            self.writer.push(token, self.level, self.gap);
            self.next_statement();
            self.cursor_query = true;
        } else if self.header == Some(Header::Routine) && token.any_word(&["IS", "AS"]) {
            if next.is_some_and(|next| next.any_word(&["LANGUAGE", "EXTERNAL"])) {
                self.header = None;
                return Some(false);
            }
            self.open(token, FrameKind::Declaration, self.gap);
        } else if self.header == Some(Header::Trigger)
            && token.word("COMPOUND")
            && next.is_some_and(|next| next.word("TRIGGER"))
        {
            self.writer.push(token, self.level, Gap::Line);
            self.header = Some(Header::CompoundTrigger);
            self.at_boundary = false;
            self.gap = Gap::Inline;
        } else if self.header == Some(Header::CompoundTrigger) && token.word("TRIGGER") {
            self.open(token, FrameKind::Compound, self.gap);
        } else if self.at_boundary
            && frame.is_some_and(|frame| frame.kind == FrameKind::Compound)
            && token.any_word(&["BEFORE", "AFTER", "INSTEAD"])
        {
            self.start_header(token, Header::Routine, Gap::Line);
        } else if self.at_boundary && token.word("CASE") {
            self.open(token, FrameKind::Case, Gap::Line);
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
            self.start_header(token, Header::Branch, Gap::Line);
        } else if self.at_boundary
            && token.any_word(&["ELSE", "ELSIF"])
            && (frame.is_some_and(|frame| matches!(frame.kind, FrameKind::If | FrameKind::Case))
                || self.fragment && frame.is_none())
        {
            self.level = frame.map_or(0, |frame| {
                frame.level + usize::from(frame.kind == FrameKind::Case)
            });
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
            let frame = self.frames.pop()?;
            let qualifier = match frame.kind {
                FrameKind::If => "IF",
                FrameKind::Case => "CASE",
                FrameKind::Loop => "LOOP",
                _ => "",
            };
            if !qualifier.is_empty() && !next.is_some_and(|next| next.word(qualifier)) {
                return None;
            }
            self.level = frame.level;
            self.writer.push(token, self.level, Gap::Line);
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
        });
        self.level += 1;
        self.next_statement();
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

fn statement_end(tokens: &[Lexeme<'_>], start: usize) -> Option<usize> {
    let mut parentheses = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(start) {
        match token.text {
            "(" => parentheses += 1,
            ")" => parentheses = parentheses.checked_sub(1)?,
            ";" if parentheses == 0 => return Some(index + 1),
            _ => {}
        }
    }
    (parentheses == 0).then_some(tokens.len())
}
