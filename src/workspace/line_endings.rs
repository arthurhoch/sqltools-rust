use std::{borrow::Cow, ops::Range};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum LineEnding {
    #[default]
    Preserve,
    Windows,
    Unix,
    LegacySqlTools,
    ClassicMac,
}

impl LineEnding {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Preserve => "Preserve Existing",
            Self::Windows => "Windows (CRLF)",
            Self::Unix => "Unix (LF)",
            Self::LegacySqlTools => "SQLTools Old Mac (LFCR)",
            Self::ClassicMac => "Classic Mac (CR)",
        }
    }

    pub(crate) const fn storage_name(self) -> &'static str {
        match self {
            Self::Preserve => "preserve",
            Self::Windows => "crlf",
            Self::Unix => "lf",
            Self::LegacySqlTools => "lfcr",
            Self::ClassicMac => "cr",
        }
    }

    pub(crate) fn from_storage(name: &str) -> Option<Self> {
        match name {
            "preserve" => Some(Self::Preserve),
            "crlf" => Some(Self::Windows),
            "lf" => Some(Self::Unix),
            "lfcr" => Some(Self::LegacySqlTools),
            "cr" => Some(Self::ClassicMac),
            _ => None,
        }
    }

    pub(super) fn render(self, text: &str) -> Cow<'_, str> {
        let separator = match self {
            Self::Preserve => return Cow::Borrowed(text),
            Self::Windows => "\r\n",
            Self::Unix => "\n",
            Self::LegacySqlTools => "\n\r",
            Self::ClassicMac => "\r",
        };
        if !line_breaks(text).any(|(_, ending)| ending != self) {
            return Cow::Borrowed(text);
        }
        let mut output = String::with_capacity(text.len());
        let mut copied = 0;
        for (line, _) in line_breaks(text) {
            output.push_str(&text[copied..line.start]);
            output.push_str(separator);
            copied = line.end;
        }
        output.push_str(&text[copied..]);
        Cow::Owned(output)
    }
}

pub(crate) fn prepare_editor_text(text: String) -> (String, LineEnding) {
    let (ending, normalize) = editor_line_ending(&text);
    if normalize {
        (LineEnding::Unix.render(&text).into_owned(), ending)
    } else {
        (text, ending)
    }
}

fn editor_line_ending(text: &str) -> (LineEnding, bool) {
    let mut endings = line_breaks(text);
    let Some((_, first)) = endings.next() else {
        return (LineEnding::Preserve, false);
    };
    let mut mixed = false;
    let old_mac = |ending| matches!(ending, LineEnding::LegacySqlTools | LineEnding::ClassicMac);
    let mut normalize = old_mac(first);
    for (_, ending) in endings {
        mixed |= ending != first;
        normalize |= old_mac(ending);
    }
    if normalize || !mixed {
        (first, normalize)
    } else {
        (LineEnding::Preserve, false)
    }
}

fn line_breaks(text: &str) -> impl Iterator<Item = (Range<usize>, LineEnding)> + '_ {
    let mut start = 0;
    let first = text
        .find(['\n', '\r'])
        .map_or(&[][..], |offset| &text.as_bytes()[offset..]);
    let legacy = match first {
        [b'\n', b'\r', b'\n', b'\r', ..] => true,
        [b'\n', b'\r', b'\n', ..] => false,
        [b'\n', b'\r', ..] => true,
        _ => false,
    };
    std::iter::from_fn(move || {
        let at = start + text[start..].find(['\n', '\r'])?;
        let (length, ending) = match &text.as_bytes()[at..] {
            [b'\r', b'\n', ..] => (2, LineEnding::Windows),
            [b'\n', b'\r', b'\n', ..] if !legacy => (1, LineEnding::Unix),
            [b'\n', b'\r', ..] => (2, LineEnding::LegacySqlTools),
            [b'\r', ..] => (1, LineEnding::ClassicMac),
            _ => (1, LineEnding::Unix),
        };
        start = at + length;
        Some((at..start, ending))
    })
}
