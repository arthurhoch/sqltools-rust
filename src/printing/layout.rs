use std::array;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{
    Align, Document, Draw, Face, POINTS_PER_MM, Page, PrintError, PrintMetadata, PrintSettings,
    PrintSource, PrintTable, Rect,
};

const MAX_PAGES: usize = 20_000;
const WIDTH_SAMPLE_ROWS: usize = 64;

type Result<T> = std::result::Result<T, PrintError>;

pub(super) fn paginate(
    source: PrintSource<'_>,
    settings: &PrintSettings,
    metadata: &PrintMetadata,
    measure: impl FnMut(&str, Face) -> Result<f32>,
) -> Result<Document> {
    let mut layout = Layout::new(settings, measure)?;
    let mut pages = match source {
        PrintSource::Worksheet {
            text,
            first_line,
            tab_width,
        } => layout.worksheet(text, first_line, tab_width, settings.line_numbers)?,
        PrintSource::Grid(table) => layout.table(table)?,
    };
    let total = pages.len();
    for (index, page) in pages.iter_mut().enumerate() {
        layout.decorate(page, settings, metadata, index + 1, total)?;
    }
    Ok(Document {
        width: layout.width,
        height: layout.height,
        monochrome: settings.monochrome,
        pages,
    })
}

struct Layout<M> {
    width: f32,
    height: f32,
    line_height: f32,
    paper: Rect,
    body: Rect,
    measure: M,
}

impl<M: FnMut(&str, Face) -> Result<f32>> Layout<M> {
    fn new(settings: &PrintSettings, measure: M) -> Result<Self> {
        let (mut width, mut height) = settings.paper.millimeters();
        if settings.landscape {
            std::mem::swap(&mut width, &mut height);
        }
        width *= POINTS_PER_MM;
        height *= POINTS_PER_MM;
        let margins = settings.margins;
        let limits = [
            margins.left_mm,
            margins.right_mm,
            margins.top_mm,
            margins.bottom_mm,
        ];
        if !limits
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0)
            || !settings.font_size.is_finite()
            || settings.font_size < 1.0
        {
            return Err(PrintError::PageSize);
        }
        let line_height = settings.font_size * 1.4;
        let paper = Rect {
            x: margins.left_mm * POINTS_PER_MM,
            y: margins.top_mm * POINTS_PER_MM,
            width: width - (margins.left_mm + margins.right_mm) * POINTS_PER_MM,
            height: height - (margins.top_mm + margins.bottom_mm) * POINTS_PER_MM,
        };
        let header = decoration_height(&settings.header, line_height);
        let footer = decoration_height(&settings.footer, line_height);
        let body = Rect {
            y: paper.y + header,
            height: paper.height - header - footer,
            ..paper
        };
        if body.width < line_height || body.height < line_height || !line_height.is_finite() {
            return Err(PrintError::PageSize);
        }
        Ok(Self {
            width,
            height,
            line_height,
            paper,
            body,
            measure,
        })
    }

    fn worksheet(
        &mut self,
        text: &str,
        first_line: usize,
        tab_width: usize,
        line_numbers: bool,
    ) -> Result<Vec<Page>> {
        let lines = text.split('\n');
        let last_line = first_line.saturating_add(lines.clone().count().saturating_sub(1));
        let gutter = if line_numbers {
            (self.measure)(&last_line.to_string(), Face::Annotation)? + self.line_height / 2.0
        } else {
            0.0
        };
        let contents = self.body.width - gutter;
        if contents < self.line_height / 2.0 {
            return Err(PrintError::PageSize);
        }

        let line_limit = (self.body.height / self.line_height).floor() as usize;
        let mut pages = vec![Page::default()];
        let mut slot = 0;
        for (index, source) in lines.enumerate() {
            let expanded = expand_tabs(source.trim_end_matches('\r'), tab_width);
            let wrapped = self.wrap(&expanded, contents, Face::Worksheet)?;
            for (fragment, value) in wrapped.into_iter().enumerate() {
                if slot == line_limit {
                    new_page(&mut pages)?;
                    slot = 0;
                }
                let y = self.body.y + self.line_height * slot as f32;
                let page = pages.last_mut().ok_or(PrintError::PageLimit)?;
                if line_numbers && fragment == 0 {
                    page.draw.push(Draw::Text {
                        rect: Rect {
                            x: self.body.x,
                            y,
                            width: gutter - self.line_height / 4.0,
                            height: self.line_height,
                        },
                        face: Face::Annotation,
                        align: Align::End,
                        value: first_line.saturating_add(index).to_string(),
                    });
                }
                page.draw.push(Draw::Text {
                    rect: Rect {
                        x: self.body.x + gutter,
                        y,
                        width: contents,
                        height: self.line_height,
                    },
                    face: Face::Worksheet,
                    align: Align::Start,
                    value,
                });
                slot += 1;
            }
        }
        Ok(pages)
    }

    fn table(&mut self, table: &PrintTable) -> Result<Vec<Page>> {
        if table.headers.is_empty() {
            return Err(PrintError::EmptyGrid);
        }
        if table.rows.iter().any(|row| row.len() > table.headers.len()) {
            return Err(PrintError::GridWidth);
        }
        let pad = self.line_height / 4.0;
        let mut widths = self.column_widths(table, pad)?;
        let repeat = table.repeat_first_column && widths.len() > 1;
        if repeat {
            widths[0] = widths[0].min(self.body.width * 0.4);
        }
        let mut pages = Vec::new();
        for band in column_bands(&widths, self.body.width, repeat) {
            let headers = band
                .iter()
                .map(|column| {
                    let value = expand_tabs(&table.headers[column.index], 4);
                    self.wrap(&value, column.width - 2.0 * pad, Face::Heading)
                })
                .collect::<Result<Vec<_>>>()?;
            let header_lines = row_lines(&headers);
            let slots = (self.body.height / self.line_height).floor() as usize;
            if header_lines > slots || header_lines == slots && !table.rows.is_empty() {
                return Err(PrintError::TableHeader);
            }
            let mut slot = header_lines;
            self.start_band(&mut pages, &band, &headers, pad)?;
            for source in &table.rows {
                let cells = band
                    .iter()
                    .map(|column| {
                        let value = source
                            .get(column.index)
                            .map_or("", |cell| cell.text.as_str());
                        self.wrap(&expand_tabs(value, 4), column.width - 2.0 * pad, Face::Grid)
                    })
                    .collect::<Result<Vec<_>>>()?;
                let lines = row_lines(&cells);
                let mut written = 0;
                while written < lines {
                    if slot == slots
                        || written == 0 && lines <= slots - header_lines && lines > slots - slot
                    {
                        self.start_band(&mut pages, &band, &headers, pad)?;
                        slot = header_lines;
                    }
                    let count = (slots - slot).min(lines - written);
                    let page = pages.last_mut().ok_or(PrintError::PageLimit)?;
                    self.draw_row(
                        page,
                        &band,
                        &cells,
                        RowSection {
                            offset: written,
                            count,
                            slot,
                            pad,
                            header: false,
                        },
                        |index| source.get(index).is_some_and(|cell| cell.numeric),
                    );
                    written += count;
                    slot += count;
                }
            }
        }
        Ok(pages)
    }

    fn column_widths(&mut self, table: &PrintTable, pad: f32) -> Result<Vec<f32>> {
        let min = (self.line_height * 3.0).min(self.body.width / 2.0);
        let max = (self.body.width * 0.55).max(min);
        let mut widths = Vec::with_capacity(table.headers.len());
        for (index, header) in table.headers.iter().enumerate() {
            let mut width = (self.measure)(sample_line(header), Face::Heading)? + 2.0 * pad;
            for row in table.rows.iter().take(WIDTH_SAMPLE_ROWS) {
                if width >= max {
                    break;
                }
                if let Some(cell) = row.get(index) {
                    width =
                        width.max((self.measure)(sample_line(&cell.text), Face::Grid)? + 2.0 * pad);
                }
            }
            widths.push(width.clamp(min, max));
        }
        Ok(widths)
    }

    fn start_band(
        &self,
        pages: &mut Vec<Page>,
        band: &[TableColumn],
        headers: &[Vec<String>],
        pad: f32,
    ) -> Result<()> {
        let page = new_page(pages)?;
        self.draw_row(
            page,
            band,
            headers,
            RowSection {
                offset: 0,
                count: row_lines(headers),
                slot: 0,
                pad,
                header: true,
            },
            |_| false,
        );
        Ok(())
    }

    fn draw_row(
        &self,
        page: &mut Page,
        band: &[TableColumn],
        cells: &[Vec<String>],
        section: RowSection,
        numeric: impl Fn(usize) -> bool,
    ) {
        let y = self.body.y + self.line_height * section.slot as f32;
        let height = self.line_height * section.count as f32;
        let face = if section.header {
            Face::Heading
        } else {
            Face::Grid
        };
        let mut x = self.body.x;
        for (column, lines) in band.iter().zip(cells) {
            let rect = Rect {
                x,
                y,
                width: column.width,
                height,
            };
            page.draw.push(Draw::Box {
                rect,
                header: section.header,
            });
            let align = if numeric(column.index) {
                Align::End
            } else {
                Align::Start
            };
            for (offset, value) in lines
                .iter()
                .skip(section.offset)
                .take(section.count)
                .enumerate()
            {
                page.draw.push(Draw::Text {
                    rect: Rect {
                        x: x + section.pad,
                        y: y + self.line_height * offset as f32,
                        width: column.width - 2.0 * section.pad,
                        height: self.line_height,
                    },
                    face,
                    align,
                    value: value.clone(),
                });
            }
            x += column.width;
        }
    }

    fn wrap(&mut self, value: &str, width: f32, face: Face) -> Result<Vec<String>> {
        if width <= 0.0 {
            return Err(PrintError::PageSize);
        }
        let mut wrapped = Vec::new();
        for line in value.split('\n') {
            let line = line.trim_end_matches('\r');
            if (self.measure)(line, face)? <= width {
                wrapped.push(line.to_owned());
                continue;
            }
            let boundaries: Vec<_> = line
                .grapheme_indices(true)
                .map(|(start, _)| start)
                .chain([line.len()])
                .collect();
            let mut start = 0;
            while start + 1 < boundaries.len() {
                let next = self.fit(line, &boundaries, start, width, face)?;
                if start == next {
                    return Err(PrintError::PageSize);
                }
                wrapped.push(line[boundaries[start]..boundaries[next]].to_owned());
                start = next;
            }
        }
        Ok(wrapped)
    }

    fn fit(
        &mut self,
        line: &str,
        boundaries: &[usize],
        start: usize,
        width: f32,
        face: Face,
    ) -> Result<usize> {
        let end = boundaries.len() - 1;
        let fits = |measure: &mut M, index: usize| {
            Ok::<_, PrintError>(
                measure(&line[boundaries[start]..boundaries[index]], face)? <= width,
            )
        };
        let mut low = start;
        let mut high = (start + 1).min(end);
        while high < end && fits(&mut self.measure, high)? {
            low = high;
            high = (start + (high - start) * 2).min(end);
        }
        if high == end && fits(&mut self.measure, high)? {
            return Ok(high);
        }
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if fits(&mut self.measure, middle)? {
                low = middle;
            } else {
                high = middle;
            }
        }
        Ok(low)
    }

    fn decorate(
        &mut self,
        page: &mut Page,
        settings: &PrintSettings,
        metadata: &PrintMetadata,
        index: usize,
        total: usize,
    ) -> Result<()> {
        let footer_y = self.paper.y + self.paper.height - self.line_height;
        for (template, y) in [
            (&settings.header, self.paper.y),
            (&settings.footer, footer_y),
        ] {
            if template.is_empty() {
                continue;
            }
            let texts = decoration(template, metadata, index, total);
            let count = texts.iter().filter(|value| !value.is_empty()).count();
            let fill = if count == 2 && !texts[1].is_empty() {
                3
            } else {
                count.max(1)
            };
            let slot = self.paper.width / fill as f32;
            for (part, value) in texts.into_iter().enumerate() {
                if value.is_empty() {
                    continue;
                }
                let (align, x) = match part {
                    0 => (Align::Start, self.paper.x),
                    1 => (
                        Align::Center,
                        self.paper.x + (self.paper.width - slot) / 2.0,
                    ),
                    _ => (Align::End, self.paper.x + self.paper.width - slot),
                };
                let value = self.ellipsize(value, slot)?;
                page.draw.push(Draw::Text {
                    rect: Rect {
                        x,
                        y,
                        width: slot,
                        height: self.line_height,
                    },
                    face: Face::Annotation,
                    align,
                    value,
                });
            }
        }
        Ok(())
    }

    fn ellipsize(&mut self, value: String, width: f32) -> Result<String> {
        if (self.measure)(&value, Face::Annotation)? <= width {
            return Ok(value);
        }
        let ellipsis = (self.measure)("…", Face::Annotation)?;
        if width <= ellipsis {
            return Ok(String::new());
        }
        let boundaries: Vec<_> = value
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .chain([value.len()])
            .collect();
        let fit = self.fit(&value, &boundaries, 0, width - ellipsis, Face::Annotation)?;
        Ok(format!("{}…", &value[..boundaries[fit]]))
    }
}

#[derive(Clone, Copy)]
struct TableColumn {
    index: usize,
    width: f32,
}

struct RowSection {
    offset: usize,
    count: usize,
    slot: usize,
    pad: f32,
    header: bool,
}

fn column_bands(widths: &[f32], width: f32, repeat: bool) -> Vec<Vec<TableColumn>> {
    let mut bands = Vec::new();
    let label = repeat.then(|| TableColumn {
        index: 0,
        width: widths[0],
    });
    let available = width - label.map_or(0.0, |column| column.width);
    let mut remaining = available;
    let mut columns: Vec<_> = label.into_iter().collect();
    for (index, desired) in widths.iter().enumerate().skip(usize::from(repeat)) {
        let size = desired.min(available);
        if size > remaining && columns.len() > usize::from(repeat) {
            bands.push(std::mem::take(&mut columns));
            columns.extend(label);
            remaining = available;
        }
        columns.push(TableColumn { index, width: size });
        remaining -= size;
    }
    if !columns.is_empty() {
        bands.push(columns);
    }
    bands
}

fn row_lines(cells: &[Vec<String>]) -> usize {
    cells.iter().map(Vec::len).max().unwrap_or(1)
}

fn new_page(pages: &mut Vec<Page>) -> Result<&mut Page> {
    if pages.len() >= MAX_PAGES {
        return Err(PrintError::PageLimit);
    }
    pages.push(Page::default());
    pages.last_mut().ok_or(PrintError::PageLimit)
}

fn sample_line(text: &str) -> &str {
    let line = text.split('\n').next().unwrap_or_default();
    let end = line
        .grapheme_indices(true)
        .nth(96)
        .map_or(line.len(), |(index, _)| index);
    &line[..end]
}

fn expand_tabs(text: &str, tab_width: usize) -> String {
    if !text.contains('\t') {
        return text.to_owned();
    }
    let tab_width = tab_width.clamp(1, 32);
    let mut column = 0;
    let mut expanded = String::with_capacity(text.len());
    for cluster in text.graphemes(true) {
        if cluster == "\t" {
            let spaces = tab_width - column % tab_width;
            expanded.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            expanded.push_str(cluster);
            column = if cluster.contains('\n') {
                0
            } else {
                column + cluster.width()
            };
        }
    }
    expanded
}

fn decoration_height(template: &str, line_height: f32) -> f32 {
    if template.is_empty() {
        0.0
    } else {
        line_height * 1.5
    }
}

fn decoration(template: &str, metadata: &PrintMetadata, page: usize, total: usize) -> [String; 3] {
    let mut parts = array::from_fn(|_| String::new());
    let mut part = 0;
    let mut chars = template.chars().peekable();
    let page = page.to_string();
    let total = total.to_string();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            parts[part].push(ch);
            continue;
        }
        let value = match chars.peek() {
            Some('&') => "&",
            Some('b') if part == 2 => break,
            Some('b') => {
                part += 1;
                chars.next();
                continue;
            }
            Some('F') => &metadata.title,
            Some('p') => &page,
            Some('P') => &total,
            Some('d') => &metadata.short_date,
            Some('D') => &metadata.long_date,
            Some('t') => &metadata.local_time,
            Some('T') => &metadata.time_24h,
            _ => {
                parts[part].push('&');
                continue;
            }
        };
        chars.next();
        parts[part].push_str(value);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printing::{Margins, PrintCell};

    fn metadata() -> PrintMetadata {
        PrintMetadata {
            title: "Gerência.sql".into(),
            short_date: "01/12/2026".into(),
            long_date: "Tuesday, December 1, 2026".into(),
            local_time: "4:32 PM".into(),
            time_24h: "16:32".into(),
        }
    }

    fn measure(text: &str, _: Face) -> Result<f32> {
        Ok(text.graphemes(true).count() as f32 * 6.0)
    }

    fn narrow(body_width: f32, rows: usize, decorate: bool) -> PrintSettings {
        let line = 14.0;
        let content_height = (rows as f32 + 0.25) * line;
        let reserved = if decorate { line * 3.0 } else { 0.0 };
        let mut settings = PrintSettings {
            margins: Margins {
                left_mm: 0.0,
                top_mm: 0.0,
                right_mm: 210.0 - body_width / POINTS_PER_MM,
                bottom_mm: 297.0 - (content_height + reserved) / POINTS_PER_MM,
            },
            ..Default::default()
        };
        if !decorate {
            settings.header.clear();
            settings.footer.clear();
        }
        settings
    }

    fn strings(page: &Page, role: Face) -> Vec<&str> {
        page.draw
            .iter()
            .filter_map(|draw| match draw {
                Draw::Text { face, value, .. } if *face == role => Some(value.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn classic_header_literals_and_footer_numbers_are_expanded_per_page() {
        let values = decoration("&F&&&b&d &D&b&p / &P &t &T &x", &metadata(), 3, 5);
        assert_eq!(
            values,
            [
                "Gerência.sql&",
                "01/12/2026 Tuesday, December 1, 2026",
                "3 / 5 4:32 PM 16:32 &x",
            ]
        );
        let doc = paginate(
            PrintSource::Worksheet {
                text: "one\r\ntwo\nthree\nfour\nfive",
                first_line: 12,
                tab_width: 4,
            },
            &narrow(330.0, 2, true),
            &metadata(),
            measure,
        )
        .unwrap();
        assert_eq!(doc.pages.len(), 3);
        assert_eq!(strings(&doc.pages[0], Face::Worksheet), ["one", "two"]);
        assert_eq!(strings(&doc.pages[1], Face::Worksheet), ["three", "four"]);
        assert_eq!(
            strings(&doc.pages[2], Face::Annotation),
            [
                "16",
                "Gerência.sql",
                "Tuesday, December 1, 2026",
                "Page 3 of 3"
            ]
        );
    }

    #[test]
    fn worksheet_wrap_preserves_graphemes_and_tab_stops() {
        let mut settings = narrow(25.0, 1, false);
        settings.line_numbers = false;
        let original = "a\u{301}b🌍c\te";
        let doc = paginate(
            PrintSource::Worksheet {
                text: original,
                first_line: 1,
                tab_width: 4,
            },
            &settings,
            &metadata(),
            measure,
        )
        .unwrap();
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(strings(&doc.pages[0], Face::Worksheet), ["a\u{301}b🌍c"]);
        assert_eq!(strings(&doc.pages[1], Face::Worksheet), ["   e"]);
    }

    #[test]
    fn wide_tables_repeat_headers_and_keys_and_continue_long_cells() {
        let text = "à".repeat(36);
        let table = PrintTable {
            headers: ["KEY", "DETAIL", "NUMBER"].map(str::to_owned).to_vec(),
            rows: vec![vec![
                PrintCell {
                    text: "R1".into(),
                    numeric: false,
                },
                PrintCell {
                    text: text.clone(),
                    numeric: false,
                },
                PrintCell {
                    text: "123.40".into(),
                    numeric: true,
                },
            ]],
            repeat_first_column: true,
        };
        let doc = paginate(
            PrintSource::Grid(&table),
            &narrow(100.0, 3, false),
            &metadata(),
            measure,
        )
        .unwrap();
        assert!(doc.pages.len() > 2);
        let mut details = String::new();
        let mut numeric = false;
        for page in &doc.pages {
            let headers = strings(page, Face::Heading);
            assert_eq!(headers[0], "KEY");
            assert_eq!(headers.len(), 2);
            for draw in &page.draw {
                let rect = match draw {
                    Draw::Box { rect, .. } | Draw::Text { rect, .. } => rect,
                };
                assert!(rect.x + rect.width <= 100.01);
                assert!(rect.y + rect.height <= 45.51);
                if let Draw::Text {
                    face: Face::Grid,
                    value,
                    align,
                    ..
                } = draw
                {
                    if headers[1] == "DETAIL" && value != "R1" {
                        details.push_str(value);
                    } else if value == "123.40" {
                        numeric = matches!(align, Align::End);
                    }
                }
            }
        }
        assert_eq!(details, text);
        assert!(numeric);
    }

    #[test]
    fn invalid_margins_and_mismatched_fields_are_reported() {
        let config = PrintSettings {
            margins: Margins {
                top_mm: f32::NAN,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(matches!(
            paginate(
                PrintSource::Worksheet {
                    text: "",
                    first_line: 1,
                    tab_width: 4
                },
                &config,
                &metadata(),
                measure
            ),
            Err(PrintError::PageSize)
        ));
        let table = PrintTable {
            headers: vec!["KEY".into()],
            rows: vec![vec![PrintCell::default(), PrintCell::default()]],
            repeat_first_column: false,
        };
        assert!(matches!(
            paginate(
                PrintSource::Grid(&table),
                &PrintSettings::default(),
                &metadata(),
                measure
            ),
            Err(PrintError::GridWidth)
        ));
    }
}
