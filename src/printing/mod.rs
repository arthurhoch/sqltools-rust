mod layout;
mod pdf;
mod spool;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub(crate) use pdf::{PreparedPrint, PreviewImage, prepare};
pub(crate) use spool::{PrintJob, Printer, printers, submit};

const POINTS_PER_MM: f32 = 72.0 / 25.4;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum PaperSize {
    #[default]
    A4,
    Letter,
    Legal,
}

impl PaperSize {
    pub(crate) const ALL: [Self; 3] = [Self::A4, Self::Letter, Self::Legal];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::Letter => "Letter",
            Self::Legal => "Legal",
        }
    }

    fn millimeters(self) -> (f32, f32) {
        match self {
            Self::A4 => (210.0, 297.0),
            Self::Letter => (215.9, 279.4),
            Self::Legal => (215.9, 355.6),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct Margins {
    pub left_mm: f32,
    pub right_mm: f32,
    pub top_mm: f32,
    pub bottom_mm: f32,
}

impl Default for Margins {
    fn default() -> Self {
        Self {
            left_mm: 20.0,
            right_mm: 10.0,
            top_mm: 10.0,
            bottom_mm: 10.0,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct PrintSettings {
    pub paper: PaperSize,
    pub landscape: bool,
    pub margins: Margins,
    pub header: String,
    pub footer: String,
    pub monochrome: bool,
    pub line_numbers: bool,
    pub font_size: f32,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            paper: PaperSize::A4,
            landscape: false,
            margins: Margins::default(),
            header: "&F&b&b&D".into(),
            footer: "&bPage &p of &P".into(),
            monochrome: false,
            line_numbers: true,
            font_size: 10.0,
        }
    }
}

pub(crate) struct PrintMetadata {
    title: String,
    short_date: String,
    long_date: String,
    local_time: String,
    time_24h: String,
}

impl PrintMetadata {
    pub(crate) fn now(title: String) -> Self {
        let now = time::OffsetDateTime::now_local().unwrap();
        Self {
            title,
            short_date: now
                .format(&time::macros::format_description!("[year]-[month]-[day]"))
                .unwrap(),
            long_date: now
                .format(&time::macros::format_description!(
                    "[weekday repr:long], [month repr:long] [day], [year]"
                ))
                .unwrap(),
            local_time: now
                .format(&time::macros::format_description!(
                    "[hour]:[minute]:[second]"
                ))
                .unwrap(),
            time_24h: now
                .format(&time::macros::format_description!(
                    "[hour]:[minute]:[second]"
                ))
                .unwrap(),
        }
    }
}

pub(crate) enum PrintSource<'a> {
    Worksheet {
        text: &'a str,
        first_line: usize,
        tab_width: usize,
    },
    Grid(&'a PrintTable),
}

#[derive(Default)]
pub(crate) struct PrintTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<PrintCell>>,
    // The first column carries the row labels and is repeated on horizontal bands.
    pub repeat_first_column: bool,
}

#[derive(Default)]
pub(crate) struct PrintCell {
    pub text: String,
    pub numeric: bool,
}

#[derive(Debug, Error)]
pub(crate) enum PrintError {
    #[error("The paper, margins and font size must leave space for the content.")]
    PageSize,
    #[error("The result does not contain any printable columns.")]
    EmptyGrid,
    #[error("A result row contains more fields than the header.")]
    GridWidth,
    #[error("A repeated table header does not fit on the page.")]
    TableHeader,
    #[error("The document is too long. Narrow the print selection.")]
    PageLimit,
    #[error("No permitted font is available for a character in the document.")]
    MissingGlyph,
    #[error("Could not embed the print font.")]
    Font,
    #[error("Could not generate the PDF.")]
    Pdf,
    #[error("Could not render the print preview.")]
    Preview,
    #[error("The selected page range is empty or outside the document.")]
    PageRange,
    #[error("The system printing service is unavailable.")]
    Spooler,
    #[error("The printing service rejected the job.")]
    PrintJob,
    #[cfg(windows)]
    #[error("The selected printer does not support the paper or orientation.")]
    PrinterPaper,
    #[cfg(windows)]
    #[error("The print job was canceled.")]
    Canceled,
    #[error("Could not access the print file.")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Face {
    Worksheet,
    Grid,
    Heading,
    Annotation,
}

#[derive(Clone, Copy)]
enum Align {
    Start,
    Center,
    End,
}

enum Draw {
    Text {
        rect: Rect,
        face: Face,
        align: Align,
        value: String,
    },
    Box {
        rect: Rect,
        header: bool,
    },
}

#[derive(Default)]
struct Page {
    draw: Vec<Draw>,
}

struct Document {
    width: f32,
    height: f32,
    monochrome: bool,
    pages: Vec<Page>,
}
