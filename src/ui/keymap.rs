use std::time::{Duration, Instant};

use eframe::egui::{Event, InputState, Key, Modifiers};

pub(super) const CHORD_TIMEOUT: Duration = Duration::from_secs(1);

pub(super) struct Keymap {
    entries: Vec<Entry>,
}

pub(super) struct Entry {
    pub(super) command: String,
    pub(super) shortcut: Option<Shortcut>,
    pub(super) shortcut_label: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Shortcut {
    first: Stroke,
    second: Option<KeyName>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stroke {
    key: KeyName,
    modifiers: Modifiers,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyName {
    Logical(Key),
    Virtual(Key),
}

#[derive(Clone, Copy)]
struct Press {
    key: Key,
    physical: Option<Key>,
    modifiers: Modifiers,
}

#[derive(Clone, Copy)]
struct Pending {
    prefix: Stroke,
    until: Instant,
}

#[derive(Default)]
pub(super) struct ChordState(Option<Pending>);

impl ChordState {
    pub(super) fn clear(&mut self) {
        self.0 = None;
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Dispatch<'a> {
    Ignored,
    Waiting,
    Matched(&'a str),
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
#[error("Invalid keymap on line {line}. {detail}")]
pub(super) struct ParseError {
    line: usize,
    detail: &'static str,
}

impl Keymap {
    pub(super) fn parse(text: &str) -> Result<Self, ParseError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut entries = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.split_once('#').map_or(line, |(before, _)| before);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let error = |detail| ParseError {
                line: index + 1,
                detail,
            };
            let (name, keys) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            if !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_'))
            {
                return Err(error("Expected a command name."));
            }
            let keys = keys.trim();
            let shortcut = if keys.is_empty() {
                None
            } else {
                Some(Shortcut::parse(keys).map_err(error)?)
            };
            entries.push(Entry {
                command: name.into(),
                shortcut,
                shortcut_label: keys.into(),
            });
        }
        Ok(Self { entries })
    }

    pub(super) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(super) fn inherit_missing(&mut self, defaults: Self) {
        for entry in defaults.entries {
            if !self.entries.iter().any(|existing| {
                existing.command == entry.command || existing.shortcut == entry.shortcut
            }) {
                self.entries.push(entry);
            }
        }
    }

    pub(super) fn dispatch(
        &self,
        state: &mut ChordState,
        events: &mut Vec<Event>,
        now: Instant,
        supports: impl Fn(&str) -> bool,
    ) -> Dispatch<'_> {
        if state.0.is_some_and(|pending| now >= pending.until) {
            state.clear();
        }
        let mut index = 0;
        while let Some(event) = events.get(index) {
            if matches!(event, Event::PointerButton { pressed: true, .. }) {
                state.clear();
            }
            let Some(press) = Press::from_event(event) else {
                index += 1;
                continue;
            };
            if let Some(pending) = state.0 {
                // Alt generates a system-key event in the legacy dialog.
                // Ctrl and Shift can remain held for the second stroke.
                if press.modifiers.alt {
                    index += 1;
                    continue;
                }
                state.clear();
                let command = self.entries.iter().rev().find_map(|entry| {
                    let shortcut = entry.shortcut?;
                    (shortcut.first == pending.prefix
                        && shortcut.second.is_some_and(|key| key.matches(press))
                        && supports(&entry.command))
                    .then_some(entry.command.as_str())
                });
                press.consume(events, index);
                return command.map_or(Dispatch::Cancelled, Dispatch::Matched);
            }
            let matched = self.entries.iter().find_map(|entry| {
                let shortcut = entry.shortcut?;
                (shortcut.first.matches(press) && supports(&entry.command))
                    .then_some((entry.command.as_str(), shortcut))
            });
            let Some((command, shortcut)) = matched else {
                index += 1;
                continue;
            };
            press.consume(events, index);
            if shortcut.second.is_none() {
                return Dispatch::Matched(command);
            }
            state.0 = Some(Pending {
                prefix: shortcut.first,
                until: now + CHORD_TIMEOUT,
            });
        }
        if state.0.is_some() {
            Dispatch::Waiting
        } else {
            Dispatch::Ignored
        }
    }
}

pub(super) fn consume_chord_key(input: &mut InputState, modifiers: Modifiers, key: Key) -> bool {
    let Some((index, press)) = input.events.iter().enumerate().find_map(|(index, event)| {
        let press = Press::from_event(event)?;
        let pattern = Modifiers {
            command: false,
            ..modifiers
        };
        (press.key == key && press.modifiers == pattern).then_some((index, press))
    }) else {
        return false;
    };
    press.consume(&mut input.events, index);
    true
}

impl Shortcut {
    fn parse(mut source: &str) -> Result<Self, &'static str> {
        let mut modifiers = Modifiers::NONE;
        let key = loop {
            let token = take_key_token(&mut source).ok_or("Expected a key.")?;
            let Some(modifier) = parse_modifier(token) else {
                break KeyName::parse(token).ok_or("Unknown key name.")?;
            };
            if modifiers.contains(modifier) {
                return Err("Repeated modifier.");
            }
            modifiers |= modifier;
            source = source
                .trim_start()
                .strip_prefix('+')
                .ok_or("Expected '+' after a modifier.")?;
        };
        let first = Stroke { key, modifiers };
        let tail = source.trim_start();
        if tail.is_empty() {
            return Ok(Self {
                first,
                second: None,
            });
        }
        let mut continuation = tail
            .strip_prefix(',')
            .ok_or("Expected a comma before the chord continuation.")?;
        let second = take_key_token(&mut continuation)
            .and_then(KeyName::parse)
            .ok_or("Expected a key after the comma.")?;
        if !continuation.trim().is_empty() {
            return Err("Expected one key after the comma.");
        }
        Ok(Self {
            first,
            second: Some(second),
        })
    }
}

impl Stroke {
    fn matches(self, press: Press) -> bool {
        self.modifiers == press.modifiers && self.key.matches(press)
    }
}

impl KeyName {
    fn parse(token: &str) -> Option<Self> {
        match token {
            // The original Win32 dictionary swaps the period and comma aliases.
            "<" | "." => Some(Self::Virtual(Key::Comma)),
            ">" | "," => Some(Self::Virtual(Key::Period)),
            "[" => Some(Self::Virtual(Key::OpenBracket)),
            "]" => Some(Self::Virtual(Key::CloseBracket)),
            "+" => Some(Self::Virtual(Key::Equals)),
            "-" => Some(Self::Virtual(Key::Minus)),
            "Num5" => Some(Self::Logical(Key::Clear)),
            "PgUp" => Some(Self::Logical(Key::PageUp)),
            "PgDown" => Some(Self::Logical(Key::PageDown)),
            name => Key::from_name(name).map(Self::Logical),
        }
    }

    fn matches(self, press: Press) -> bool {
        match self {
            Self::Logical(expected) => press.key == expected,
            Self::Virtual(expected) => press.physical == Some(expected) || press.key == expected,
        }
    }
}

impl Press {
    fn from_event(event: &Event) -> Option<Self> {
        let Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } = *event
        else {
            return None;
        };
        Some(Self {
            key,
            physical: physical_key,
            // egui mirrors Ctrl on Windows/Linux and Cmd on macOS into command.
            // Imported accelerators name the actual modifier keys.
            modifiers: Modifiers {
                command: false,
                ..modifiers
            },
        })
    }

    fn consume(self, events: &mut Vec<Event>, index: usize) {
        events.remove(index);
        let symbol = self.key.symbol_or_name();
        let types_character = self.key == Key::Space || (symbol.is_ascii() && symbol.len() == 1);
        if types_character
            && !self.modifiers.ctrl
            && !self.modifiers.mac_cmd
            && matches!(events.get(index), Some(Event::Text(_)))
        {
            // egui-winit emits printable text immediately after its key press.
            events.remove(index);
        }
    }
}

fn parse_modifier(token: &str) -> Option<Modifiers> {
    if token.eq_ignore_ascii_case("ctrl") || token.eq_ignore_ascii_case("control") {
        Some(Modifiers::CTRL)
    } else if token.eq_ignore_ascii_case("alt") {
        Some(Modifiers::ALT)
    } else if token.eq_ignore_ascii_case("shift") {
        Some(Modifiers::SHIFT)
    } else if token.eq_ignore_ascii_case("cmd") || token.eq_ignore_ascii_case("command") {
        Some(Modifiers::MAC_CMD)
    } else {
        None
    }
}

fn take_key_token<'a>(source: &mut &'a str) -> Option<&'a str> {
    let text = source.trim_start();
    let first = text.chars().next()?;
    let end = if first.is_ascii_alphanumeric() {
        text.find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(text.len())
    } else {
        first.len_utf8()
    };
    let (token, rest) = text.split_at(end);
    *source = rest;
    Some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn matches(map: &Keymap, event: Event) -> Dispatch<'_> {
        map.dispatch(
            &mut ChordState::default(),
            &mut vec![event],
            Instant::now(),
            |_| true,
        )
    }

    #[test]
    fn parses_the_classic_layout_variants_and_unbound_commands() {
        let common = "\u{feff}# OpenEditor keymap\r\n\
            File.PrintSetup\r\n\
            Edit.SetRandomBookmark.5\tCtrl+Shift+5\r\n\
            Edit.Undo Alt+Backspace\r\n\
            Edit.Undo Ctrl+Z\r\n\
            Edit.ScrollToCenter Num5\r\n\
            Window.NextWindow Ctrl+PgDown\r\n\
            # Edit.Delete Delete\r\n";
        for (shortcut, redo) in [("Ctrl+R", Key::R), ("Ctrl+Y", Key::Y)] {
            let map = Keymap::parse(&format!("{common}Edit.Redo {shortcut}")).unwrap();
            assert_eq!(map.entries().len(), 7);
            assert_eq!(map.entries()[0].command, "File.PrintSetup");
            assert!(map.entries()[0].shortcut.is_none());
            assert_eq!(
                matches(&map, key(Key::Clear, Modifiers::NONE)),
                Dispatch::Matched("Edit.ScrollToCenter")
            );
            assert_eq!(
                matches(&map, key(Key::Num5, Modifiers::NONE)),
                Dispatch::Ignored
            );
            assert_eq!(
                matches(&map, key(Key::PageDown, Modifiers::CTRL)),
                Dispatch::Matched("Window.NextWindow")
            );
            assert_eq!(
                matches(&map, key(redo, Modifiers::CTRL)),
                Dispatch::Matched("Edit.Redo")
            );
        }
    }

    #[test]
    fn normalizes_the_derived_flag_and_keeps_physical_modifiers_exact() {
        let map = Keymap::parse("File.Close Ctrl+W\nFile.Exit Cmd+W\n").unwrap();
        assert_eq!(
            matches(&map, key(Key::W, Modifiers::CTRL | Modifiers::COMMAND)),
            Dispatch::Matched("File.Close")
        );
        assert_eq!(
            matches(&map, key(Key::W, Modifiers::CTRL)),
            Dispatch::Matched("File.Close")
        );
        assert_eq!(
            matches(&map, key(Key::W, Modifiers::MAC_CMD | Modifiers::COMMAND)),
            Dispatch::Matched("File.Exit")
        );
        assert_eq!(
            matches(
                &map,
                key(
                    Key::W,
                    Modifiers::MAC_CMD | Modifiers::CTRL | Modifiers::COMMAND
                )
            ),
            Dispatch::Ignored
        );
        assert_eq!(
            matches(&map, key(Key::W, Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Ignored
        );
    }

    #[test]
    fn accepts_legacy_oem_keys_and_delimiters_as_keys() {
        let map = Keymap::parse(
            "Edit.CommentLine Ctrl+>\nEdit.Zoom Ctrl + +\nEdit.UncommentLine Ctrl+K,,\n",
        )
        .unwrap();
        assert_eq!(
            matches(&map, key(Key::Period, Modifiers::CTRL)),
            Dispatch::Matched("Edit.CommentLine")
        );
        assert_eq!(
            matches(&map, key(Key::Equals, Modifiers::CTRL)),
            Dispatch::Matched("Edit.Zoom")
        );
        let mut events = vec![
            key(Key::K, Modifiers::CTRL),
            key(Key::Period, Modifiers::SHIFT),
        ];
        assert_eq!(
            map.dispatch(
                &mut ChordState::default(),
                &mut events,
                Instant::now(),
                |_| true
            ),
            Dispatch::Matched("Edit.UncommentLine")
        );
        assert!(events.is_empty());
    }

    #[test]
    fn consumes_a_chord_and_its_text_but_keeps_later_input() {
        let map = Keymap::parse("File.Reload Ctrl+Q,R\n").unwrap();
        let mut state = ChordState::default();
        let now = Instant::now();
        let mut first = vec![key(Key::Q, Modifiers::CTRL | Modifiers::COMMAND)];
        assert_eq!(
            map.dispatch(&mut state, &mut first, now, |_| true),
            Dispatch::Waiting
        );
        assert!(first.is_empty());
        let mut next = vec![
            key(Key::R, Modifiers::NONE),
            Event::Text("r".into()),
            key(Key::A, Modifiers::NONE),
            Event::Text("a".into()),
        ];
        assert_eq!(
            map.dispatch(&mut state, &mut next, now, |_| true),
            Dispatch::Matched("File.Reload")
        );
        assert_eq!(next.len(), 2);
        assert_eq!(next[1], Event::Text("a".into()));
    }

    #[test]
    fn observes_precedence_support_and_chord_expiration() {
        let map = Keymap::parse(
            "Unknown.Command Ctrl+K,R\n\
             Edit.Old Ctrl+K,R\n\
             Edit.New Ctrl+K,R\n\
             Window.First F6\n\
             Window.Second F6\n",
        )
        .unwrap();
        let mut state = ChordState::default();
        let now = Instant::now();
        let supported = |name: &str| name != "Unknown.Command";
        let mut events = vec![key(Key::F6, Modifiers::NONE)];
        assert_eq!(
            map.dispatch(&mut state, &mut events, now, supported),
            Dispatch::Matched("Window.First")
        );
        let mut events = vec![
            key(Key::K, Modifiers::CTRL),
            key(Key::R, Modifiers::CTRL | Modifiers::SHIFT),
        ];
        assert_eq!(
            map.dispatch(&mut state, &mut events, now, supported),
            Dispatch::Matched("Edit.New")
        );
        let mut first = vec![key(Key::K, Modifiers::CTRL)];
        assert_eq!(
            map.dispatch(&mut state, &mut first, now, supported),
            Dispatch::Waiting
        );
        let mut invalid = vec![key(Key::P, Modifiers::NONE), Event::Text("p".into())];
        assert_eq!(
            map.dispatch(&mut state, &mut invalid, now, supported),
            Dispatch::Cancelled
        );
        assert!(invalid.is_empty());
        let mut first = vec![key(Key::K, Modifiers::CTRL)];
        assert_eq!(
            map.dispatch(&mut state, &mut first, now, supported),
            Dispatch::Waiting
        );
        let mut late = vec![key(Key::R, Modifiers::NONE), Event::Text("r".into())];
        assert_eq!(
            map.dispatch(&mut state, &mut late, now + CHORD_TIMEOUT, supported),
            Dispatch::Ignored
        );
        assert_eq!(late.len(), 2);
    }

    #[test]
    fn malformed_bindings_report_the_source_line() {
        for invalid in [
            "Ctrl+Ctrl+K",
            "Ctrl K",
            "Ctrl+K,",
            "Ctrl+K,R,N",
            "Ctrl+Unknown",
        ] {
            let outcome =
                Keymap::parse(&format!("File.New Ctrl+N\n# comment\nFile.Save {invalid}"));
            assert_eq!(outcome.err().unwrap().line, 3, "{invalid}");
        }
    }
}
