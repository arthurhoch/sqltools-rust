use serde::{Deserialize, Serialize};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct LobOptions {
    pub skip: bool,
    pub eager_limit: usize,
}

impl Default for LobOptions {
    fn default() -> Self {
        Self {
            skip: false,
            eager_limit: 16 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum FieldCase {
    #[default]
    Header,
    Lower,
    Upper,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct ExportOptions {
    pub delimiter: char,
    pub quote: char,
    pub escape: char,
    pub prefix: String,
    pub xml_root: String,
    pub xml_record: String,
    pub field_case: FieldCase,
    pub lowercase: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            delimiter: ',',
            quote: '"',
            escape: '"',
            prefix: String::new(),
            xml_root: "data".into(),
            xml_record: "record".into(),
            field_case: FieldCase::Header,
            lowercase: false,
        }
    }
}

impl ExportOptions {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        let valid = |c: char| c.is_ascii_graphic() || c == ' ';
        if !valid(self.delimiter)
            || !valid(self.quote)
            || !valid(self.escape)
            || self.delimiter == self.quote
            || self.delimiter == self.escape
        {
            return Err("Use a distinct separator and printable ASCII CSV characters.");
        }
        // BLOBs are encoded directly into a quoted field in the output stream.
        if [self.quote, self.escape]
            .into_iter()
            .any(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        {
            return Err(
                "CSV quote and escape must be outside the Base64 alphabet (A-Z, a-z, 0-9, +, /, =).",
            );
        }
        if self.prefix.chars().count() > 1 || self.prefix.contains(['\r', '\n']) {
            return Err("Choose a single text prefix or leave it blank.");
        }
        for tag in [&self.xml_root, &self.xml_record] {
            if tag.is_empty()
                || tag.len() > 128
                || !tag.char_indices().all(|(i, c)| {
                    c.is_alphabetic()
                        || c == '_'
                        || (i > 0 && (c.is_ascii_digit() || matches!(c, '-' | '.')))
                })
            {
                return Err("Enter valid XML names, starting with a letter or underscore.");
            }
        }
        Ok(())
    }

    // csv::Writer escapes quotes, but a reader also consumes literal escape
    // characters inside a quoted field when double quoting is disabled.
    pub(super) fn csv_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.escape != self.quote && text.contains(self.escape) {
            Cow::Owned(text.replace(self.escape, &format!("{0}{0}", self.escape)))
        } else {
            Cow::Borrowed(text)
        }
    }

    pub(super) fn writer(&self) -> csv::WriterBuilder {
        let mut builder = csv::WriterBuilder::new();
        builder
            .delimiter(self.delimiter as u8)
            .quote(self.quote as u8)
            .double_quote(self.escape == self.quote)
            .escape(self.escape as u8);
        builder
    }
}
