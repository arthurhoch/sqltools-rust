use std::ops::Range;

use eframe::egui::{Context, Event, Key};

use super::{Editor, stream_selection};
use crate::{
    script::{TokenKind, tokens},
    workspace::Settings,
};

#[derive(Default)]
pub(super) struct AutoPairs {
    closers: Vec<Closing>,
}

struct Closing {
    opening: char,
    opening_byte: usize,
    closing: char,
    trailing_bytes: usize,
}

impl Closing {
    fn position(&self, source: &str) -> Option<usize> {
        let position = source
            .len()
            .checked_sub(self.trailing_bytes + self.closing.len_utf8())?;
        (position > self.opening_byte
            && source.get(self.opening_byte..)?.starts_with(self.opening)
            && source.get(position..)?.starts_with(self.closing))
        .then_some(position)
    }
}

struct Edit {
    cursor: Range<usize>,
    changed: bool,
}

impl AutoPairs {
    fn apply(
        &mut self,
        source: &mut String,
        selection: Range<usize>,
        typed: char,
        settings: &Settings,
    ) -> Option<Edit> {
        self.closers.retain(|pair| pair.position(source).is_some());
        if !selection.is_empty() {
            let closer = opener(typed).filter(|_| settings.auto_surround)?;
            let selected = &source[selection.clone()];
            let escaped;
            let value = if typed == closer {
                escaped = selected.replace(typed, &typed.to_string().repeat(2));
                escaped.as_str()
            } else {
                selected
            };
            let inner = selection.start + typed.len_utf8();
            let end = inner + value.len();
            let replacement = format!("{typed}{value}{closer}");
            source.replace_range(selection, &replacement);
            return Some(Edit {
                cursor: inner..end,
                changed: true,
            });
        }

        if !settings.auto_close {
            return None;
        }
        let start = selection.start;
        if let Some(index) = self
            .closers
            .iter()
            .rposition(|pair| pair.closing == typed && pair.position(source) == Some(start))
        {
            self.closers.remove(index);
            let after = start + typed.len_utf8();
            return Some(Edit {
                cursor: after..after,
                changed: false,
            });
        }
        let closer = opener(typed)?;
        if !can_insert(source, start, typed) {
            return None;
        }
        let trailing_bytes = source.len() - start;
        let pair = [typed, closer].into_iter().collect::<String>();
        source.insert_str(start, &pair);
        self.closers.push(Closing {
            opening: typed,
            opening_byte: start,
            closing: closer,
            trailing_bytes,
        });
        let middle = start + typed.len_utf8();
        Some(Edit {
            cursor: middle..middle,
            changed: true,
        })
    }
}

fn opener(typed: char) -> Option<char> {
    match typed {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '\'' | '"' => Some(typed),
        _ => None,
    }
}

fn can_insert(source: &str, byte: usize, typed: char) -> bool {
    if source[byte..]
        .chars()
        .next()
        .is_some_and(|next| !next.is_whitespace() && !matches!(next, ')' | ']' | '}' | ',' | ';'))
    {
        return false;
    }
    for token in tokens(source).take_while(|token| token.bytes.start < byte) {
        if token.bytes.end < byte {
            continue;
        }
        let value = &source[token.bytes.clone()];
        let inside = token.bytes.end > byte;
        match token.kind {
            TokenKind::Word if typed == '\'' && !inside => {
                if value.eq_ignore_ascii_case("q") || value.eq_ignore_ascii_case("nq") {
                    return false;
                }
            }
            TokenKind::Comment if inside || value.starts_with("--") || !value.ends_with("*/") => {
                return false;
            }
            TokenKind::Literal if inside || value.len() <= 1 || !value.ends_with('\'') => {
                return false;
            }
            TokenKind::Identifier if inside || value.len() <= 1 || !value.ends_with('"') => {
                return false;
            }
            _ => {}
        }
    }
    true
}

impl Editor {
    pub(super) fn handle_pair_input(
        &mut self,
        context: &Context,
        source: &mut String,
        settings: &Settings,
    ) -> Option<bool> {
        if !settings.auto_close && !settings.auto_surround {
            return None;
        }
        let (event, typed) = context.input(|input| isolated_character(&input.events))?;
        let range = stream_selection(source, &self.selection);
        let edit = self.auto_pairs.apply(source, range, typed, settings)?;
        context.input_mut(|input| input.events.remove(event));
        self.select_bytes(source, edit.cursor);
        Some(edit.changed)
    }
}

fn isolated_character(events: &[Event]) -> Option<(usize, char)> {
    let mut character = None;
    for (index, event) in events.iter().enumerate() {
        match event {
            Event::Text(text) => {
                let mut chars = text.chars();
                let typed = chars.next()?;
                if chars.next().is_some() || character.replace((index, typed)).is_some() {
                    return None;
                }
            }
            Event::Paste(_) | Event::Cut | Event::Ime(_) => return None,
            Event::Key {
                key:
                    Key::Backspace
                    | Key::Delete
                    | Key::Enter
                    | Key::Tab
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::End
                    | Key::Home,
                pressed: true,
                ..
            } => return None,
            _ => {}
        }
    }
    character.filter(|(_, typed)| opener(*typed).is_some() || matches!(typed, ')' | ']' | '}'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::App;

    #[test]
    fn automatic_closers_move_past_the_matching_generated_character() {
        let settings = Settings::default();
        let mut state = AutoPairs::default();
        let mut text = "select f".to_owned();
        let at = text.len();
        let first = state.apply(&mut text, at..at, '(', &settings).unwrap();
        assert_eq!(text, "select f()");
        let at = first.cursor.start;
        let nested = state.apply(&mut text, at..at, '(', &settings).unwrap();
        let at = nested.cursor.start;
        text.insert(at, 'π');
        let at = at + "π".len();
        let nested = state.apply(&mut text, at..at, ')', &settings).unwrap();
        assert!(!nested.changed);
        let at = nested.cursor.start;
        let first = state.apply(&mut text, at..at, ')', &settings).unwrap();
        assert_eq!(first.cursor, text.len()..text.len());
        assert_eq!(text, "select f((π))");
    }

    #[test]
    fn quote_surround_doubles_the_delimiter_and_keeps_the_content_selected() {
        let settings = Settings::default();
        let mut text = "São O'Reilly".to_owned();
        let len = text.len();
        let edit = AutoPairs::default()
            .apply(&mut text, 0..len, '\'', &settings)
            .unwrap();
        assert_eq!(text, "'São O''Reilly'");
        assert_eq!(&text[edit.cursor], "São O''Reilly");
    }

    #[test]
    fn comments_q_prefixes_and_unfinished_literals_accept_the_original_keystroke() {
        let settings = Settings::default();
        for (text, typed) in [
            ("select q", '\''),
            ("select NQ", '\''),
            ("-- comment", '('),
            ("select 'plain", '\''),
            ("select q'!literal!' ", 'A'),
        ] {
            let mut text = text.to_owned();
            let at = text.len();
            assert!(
                AutoPairs::default()
                    .apply(&mut text, at..at, typed, &settings)
                    .is_none()
            );
        }
        let events = [Event::Paste("(value".into()), Event::Text("(".into())];
        assert!(isolated_character(&events).is_none());
    }

    #[test]
    fn the_focused_desktop_editor_consumes_generated_closers() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let document = app.document_mut();
        document.sheet.text = "select f".to_owned();
        let end = document.sheet.text.len();
        document.editor.select_bytes(&document.sheet.text, end..end);
        document.focus_editor(&context);

        let mut render = |events| {
            let raw = eframe::egui::RawInput {
                screen_rect: Some(eframe::egui::Rect::from_min_size(
                    eframe::egui::Pos2::ZERO,
                    eframe::egui::vec2(1150.0, 760.0),
                )),
                events,
                ..Default::default()
            };
            context
                .run_ui(raw, |ui| app.desktop(ui))
                .textures_delta
                .clear();
            app.document().sheet.text.clone()
        };
        assert_eq!(render(Vec::new()), "select f");
        assert_eq!(render(vec![Event::Text("(".into())]), "select f()");
        assert_eq!(render(vec![Event::Text("π".into())]), "select f(π)");
        assert_eq!(render(vec![Event::Text(")".into())]), "select f(π)");
        assert_eq!(app.document().editor.line_column, (1, 12));
    }
}
