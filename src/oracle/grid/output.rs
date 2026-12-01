use std::{borrow::Cow, collections::BTreeSet, fmt::Write as _, io, ops::Range};

use serde::{Deserialize, Serialize};

use super::{Cell, Grid};
use crate::oracle::quote_identifier;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum GridFormat {
    #[default]
    PlainText,
    Csv,
    Tsv,
    XmlElements,
    XmlAttributes,
    Html,
    SqlValues,
    SqlExpression,
    SqlInList,
    SqlInserts,
}

impl GridFormat {
    pub const ALL: [Self; 10] = [
        Self::PlainText,
        Self::Csv,
        Self::Tsv,
        Self::XmlElements,
        Self::XmlAttributes,
        Self::Html,
        Self::SqlValues,
        Self::SqlExpression,
        Self::SqlInList,
        Self::SqlInserts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PlainText => "Plain Text",
            Self::Csv => "CSV",
            Self::Tsv => "Tab Delimited",
            Self::XmlElements => "XML Elements",
            Self::XmlAttributes => "XML Attributes",
            Self::Html => "HTML",
            Self::SqlValues => "SQL Values",
            Self::SqlExpression => "SQL Expression",
            Self::SqlInList => "SQL IN List",
            Self::SqlInserts => "SQL INSERTs",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::PlainText => "txt",
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::XmlElements | Self::XmlAttributes => "xml",
            Self::Html => "html",
            Self::SqlValues | Self::SqlExpression | Self::SqlInList | Self::SqlInserts => "sql",
        }
    }
}

/// Coordinates in the displayed grid, where transposing exchanges rows and columns.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GridArea {
    pub rows: Range<usize>,
    pub columns: Range<usize>,
}

#[derive(Clone, Copy)]
pub struct GridView<'a> {
    pub grid: &'a Grid,
    pub transposed: bool,
    order: Option<&'a [usize]>,
    included: Option<&'a dyn Fn(usize, usize) -> bool>,
}

impl<'a> GridView<'a> {
    pub fn new(grid: &'a Grid, transposed: bool) -> Self {
        Self {
            grid,
            transposed,
            order: None,
            included: None,
        }
    }

    pub(crate) fn with_order(self, order: Option<&'a [usize]>) -> Self {
        Self { order, ..self }
    }

    pub(crate) fn with_mask(self, included: &'a dyn Fn(usize, usize) -> bool) -> Self {
        Self {
            included: Some(included),
            ..self
        }
    }

    pub(crate) fn record(self, index: usize) -> Option<usize> {
        if let Some(order) = self.order {
            order.get(index).copied()
        } else {
            (index < self.grid.rows.len()).then_some(index)
        }
    }

    pub fn size(self) -> (usize, usize) {
        let rows = self.order.map_or(self.grid.rows.len(), <[_]>::len);
        let columns = self.grid.columns.len();
        if self.transposed {
            (columns, rows)
        } else {
            (rows, columns)
        }
    }

    pub fn area(self) -> GridArea {
        let (rows, columns) = self.size();
        GridArea {
            rows: 0..rows,
            columns: 0..columns,
        }
    }

    pub fn cell(self, row: usize, column: usize) -> Option<&'a Cell> {
        if self.included.is_some_and(|included| !included(row, column)) {
            return None;
        }
        let (row, column) = if self.transposed {
            (column, row)
        } else {
            (row, column)
        };
        self.grid.rows.get(self.record(row)?)?.get(column)
    }

    pub fn header(self, column: usize) -> Cow<'a, str> {
        if self.transposed {
            Cow::Owned((column + 1).to_string())
        } else {
            Cow::Borrowed(&self.grid.columns[column].name)
        }
    }

    pub fn row_label(self, row: usize) -> Cow<'a, str> {
        if self.transposed {
            Cow::Borrowed(&self.grid.columns[row].name)
        } else {
            Cow::Owned((row + 1).to_string())
        }
    }

    pub fn metadata(self, row: usize, column: usize) -> &'a super::Column {
        &self.grid.columns[if self.transposed { row } else { column }]
    }

    pub fn column_list(self, area: &GridArea) -> String {
        let columns = if self.transposed {
            &area.rows
        } else {
            &area.columns
        };
        columns
            .clone()
            .map(|column| quote_identifier(&self.grid.columns[column].name))
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn export(
        self,
        area: &GridArea,
        format: GridFormat,
        include_headers: bool,
    ) -> io::Result<String> {
        use GridFormat::*;
        let (rows, columns) = self.size();
        if area.rows.end > rows || area.columns.end > columns {
            return Err(io::Error::other("The result selection no longer exists."));
        }
        if area.columns.is_empty() {
            return Ok(String::new());
        }
        if self.included.is_some()
            && matches!(format, SqlValues | SqlExpression | SqlInList | SqlInserts)
        {
            return Err(io::Error::other(
                "Choose a rectangular selection for SQL output.",
            ));
        }
        let headers = include_headers && !(area.rows.len() == 1 && area.columns.len() == 1);
        match format {
            PlainText => Ok(self.plain_text(area, headers)),
            Csv | Tsv => self.delimited(area, headers, if format == Csv { b',' } else { b'\t' }),
            Html => Ok(self.html(area)),
            XmlElements | XmlAttributes => Ok(self.xml(area, format == XmlAttributes)),
            SqlValues | SqlExpression | SqlInList | SqlInserts => self.sql(area, format),
        }
    }

    fn value(self, row: usize, col: usize) -> &'a str {
        match self.cell(row, col) {
            None | Some(Cell::Null) => "",
            Some(cell) => cell.text(),
        }
    }

    fn plain_text(self, area: &GridArea, headers: bool) -> String {
        let row_label_width = if headers && self.transposed {
            area.rows
                .clone()
                .map(|row| self.row_label(row).chars().count())
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let mut out = String::new();
        let widths: Vec<_> = area
            .columns
            .clone()
            .map(|column| {
                let width = area
                    .rows
                    .clone()
                    .map(|row| {
                        self.value(row, column)
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .chars()
                            .count()
                    })
                    .max()
                    .unwrap_or(0);
                if headers && !self.transposed {
                    width.max(self.header(column).chars().count())
                } else {
                    width
                }
            })
            .collect();
        if headers && !self.transposed {
            for (column, width) in area.columns.clone().zip(widths.iter().copied()) {
                if column != area.columns.start {
                    out.push(' ');
                }
                write_padded(&mut out, &self.header(column), width, false);
            }
            out.push('\n');
        }
        for row in area.rows.clone() {
            if headers && self.transposed {
                write_padded(&mut out, &self.row_label(row), row_label_width, false);
                out.push(' ');
            }
            for (column, width) in area.columns.clone().zip(widths.iter().copied()) {
                if column != area.columns.start {
                    out.push(' ');
                }
                write_padded(
                    &mut out,
                    self.value(row, column),
                    width,
                    matches!(self.cell(row, column), Some(Cell::Number(_))),
                );
            }
            if row + 1 < area.rows.end || area.columns.len() == self.size().1 && area.rows.len() > 1
            {
                out.push('\n');
            }
        }
        out
    }

    fn delimited(self, area: &GridArea, headers: bool, delimiter: u8) -> io::Result<String> {
        let mut writer = csv::WriterBuilder::new()
            .delimiter(delimiter)
            .from_writer(Vec::new());
        if headers && !self.transposed {
            writer.write_record(
                area.columns
                    .clone()
                    .map(|column| &self.grid.columns[column].name),
            )?;
        }
        for row in area.rows.clone() {
            let label = (headers && self.transposed).then(|| self.row_label(row));
            writer.write_record(
                label
                    .as_deref()
                    .into_iter()
                    .chain(area.columns.clone().map(|column| self.value(row, column))),
            )?;
        }
        let mut bytes = writer.into_inner().map_err(|error| error.into_error())?;
        if delimiter == b'\t' && bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        String::from_utf8(bytes).map_err(io::Error::other)
    }

    fn html(self, area: &GridArea) -> String {
        let mut out = String::from(
            "<!DOCTYPE html>\n<html lang=\"en\"><meta charset=\"utf-8\"><title>Query Result</title>\n<table>\n",
        );
        if !self.transposed {
            out.push_str("  <tr>");
            for col in area.columns.clone() {
                out.push_str("<th>");
                markup(&mut out, &self.header(col), false);
                out.push_str("</th>");
            }
            out.push_str("</tr>\n");
        }
        for row in area.rows.clone() {
            out.push_str("  <tr>");
            if self.transposed {
                out.push_str("<th>");
                markup(&mut out, &self.row_label(row), false);
                out.push_str("</th>");
            }
            for col in area.columns.clone() {
                out.push_str("<td style=\"white-space: pre-wrap\">");
                markup(&mut out, self.value(row, col), false);
                out.push_str("</td>");
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</table>\n</html>\n");
        out
    }

    fn xml(self, area: &GridArea, attributes: bool) -> String {
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<data>\n");
        let mut used = BTreeSet::new();
        let names: Vec<_> = area
            .columns
            .clone()
            .map(|column| {
                let name = if self.transposed {
                    format!("Column-{}", column + 1)
                } else {
                    xml_name(&self.header(column))
                };
                let mut unique = name.clone();
                let mut suffix = 2;
                while !used.insert(unique.clone()) {
                    unique = format!("{name}_{suffix}");
                    suffix += 1;
                }
                unique
            })
            .collect();
        for row in area.rows.clone() {
            if attributes {
                out.push_str("  <record");
            } else {
                out.push_str("  <record>\n");
            }
            for (col, name) in area.columns.clone().zip(&names) {
                if matches!(self.cell(row, col), None | Some(Cell::Null)) {
                    continue;
                }
                let value = self.value(row, col);
                if attributes {
                    let _ = write!(out, " {name}=\"");
                    markup(&mut out, value, true);
                    out.push('"');
                } else {
                    let _ = write!(out, "    <{name}>");
                    markup(&mut out, value, false);
                    let _ = writeln!(out, "</{name}>");
                }
            }
            out.push_str(if attributes { "/>\n" } else { "  </record>\n" });
        }
        out.push_str("</data>\n");
        out
    }

    fn sql(self, area: &GridArea, format: GridFormat) -> io::Result<String> {
        if area.rows.is_empty() {
            return Ok(String::new());
        }
        if self.transposed && format == GridFormat::SqlInserts {
            return Err(io::Error::other("Turn off Pivot to generate SQL INSERTs."));
        }
        let multiple = area.columns.len() > 1;
        let names = matches!(format, GridFormat::SqlInList | GridFormat::SqlInserts)
            .then(|| self.column_list(area));
        let mut out = String::new();
        if format == GridFormat::SqlInserts {
            out.push_str("-- Replace target_table with the destination table.\n");
        } else if let (GridFormat::SqlInList, false, Some(names)) =
            (format, self.transposed, &names)
        {
            if multiple {
                let _ = write!(out, "({names})\nIN\n(\n");
            } else {
                let _ = write!(out, "{names} IN\n(\n");
            }
        }
        for row in area.rows.clone() {
            let values = area
                .columns
                .clone()
                .map(|col| self.sql_value(row, col))
                .collect::<io::Result<Vec<_>>>()?;
            match (format, self.transposed) {
                (GridFormat::SqlExpression, true) | (GridFormat::SqlInList, true) => {
                    let name = quote_identifier(&self.row_label(row));
                    if format == GridFormat::SqlInList {
                        out.push_str("AND ");
                    }
                    if multiple {
                        let _ = writeln!(out, "{name} IN ({})", values.join(", "));
                    } else {
                        let comparison = if values[0] == "NULL" { "IS" } else { "=" };
                        let _ = writeln!(out, "{name} {comparison} {}", values[0]);
                    }
                }
                (GridFormat::SqlExpression, false) => {
                    for (column, value) in area.columns.clone().zip(values) {
                        if column != area.columns.start {
                            out.push_str(" AND ");
                        }
                        let name = quote_identifier(&self.header(column));
                        let comparison = if value == "NULL" { "IS" } else { "=" };
                        let _ = write!(out, "{name} {comparison} {value}");
                    }
                    out.push('\n');
                }
                (GridFormat::SqlInList, false) => {
                    out.push_str("  ");
                    if multiple {
                        out.push('(');
                    }
                    out.push_str(&values.join(", "));
                    if multiple {
                        out.push(')');
                    }
                    if row + 1 < area.rows.end {
                        out.push(',');
                    }
                    out.push('\n');
                }
                (GridFormat::SqlInserts, false) => {
                    let names = names.as_deref().unwrap_or_default();
                    let _ = writeln!(
                        out,
                        "INSERT INTO target_table ({names})\n  VALUES ({});",
                        values.join(", ")
                    );
                }
                _ => {
                    out.push_str(&values.join(", "));
                    out.push('\n');
                }
            }
        }
        if format == GridFormat::SqlInList && !self.transposed {
            out.push(')');
        }
        Ok(out)
    }

    fn sql_value(self, row: usize, column: usize) -> io::Result<String> {
        let cell = self.cell(row, column).unwrap_or(&Cell::Null);
        if let Cell::Text(text) = cell {
            let data_type = &self.metadata(row, column).data_type;
            if data_type == "BOOLEAN" {
                return Ok(text.to_ascii_uppercase());
            }
            if data_type == "DATE" {
                let literal = oracledb::enquote_literal(text);
                return Ok(format!("TO_DATE({literal}, 'YYYY-MM-DD\"T\"HH24:MI:SS')"));
            }
            if data_type.starts_with("TIMESTAMP") {
                let mut mask = "YYYY-MM-DD\"T\"HH24:MI:SS".to_owned();
                if text.contains('.') {
                    mask.push_str(".FF");
                }
                if let Some(utc) = text.strip_suffix('Z') {
                    mask.push_str(" TZH:TZM");
                    let literal = oracledb::enquote_literal(&format!("{utc} +00:00"));
                    return Ok(format!("TO_TIMESTAMP_TZ({literal}, '{mask}')"));
                }
                return Ok(format!(
                    "TO_TIMESTAMP({}, '{mask}')",
                    oracledb::enquote_literal(text)
                ));
            }
        }
        cell.sql().ok_or_else(|| {
            io::Error::other(
                "A selected value is truncated or cannot be represented as a SQL literal.",
            )
        })
    }
}

fn write_padded(output: &mut String, value: &str, width: usize, right: bool) {
    let padding = width.saturating_sub(value.chars().count());
    if right {
        output.extend(std::iter::repeat_n(' ', padding));
    }
    output.push_str(value);
    if !right {
        output.extend(std::iter::repeat_n(' ', padding));
    }
}

fn markup(out: &mut String, value: &str, attribute: bool) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\n' if attribute => out.push_str("&#10;"),
            '\r' if attribute => out.push_str("&#13;"),
            '\t' if attribute => out.push_str("&#9;"),
            '\u{0}'..='\u{8}'
            | '\u{B}'..='\u{C}'
            | '\u{E}'..='\u{1F}'
            | '\u{FFFE}'
            | '\u{FFFF}' => {
                out.push('\u{FFFD}');
            }
            _ => out.push(ch),
        }
    }
}

fn xml_name(value: &str) -> String {
    let mut name = String::new();
    for (index, ch) in value.chars().enumerate() {
        let valid = ch.is_ascii_alphabetic()
            || ch == '_'
            || (index > 0 && (ch.is_ascii_digit() || matches!(ch, '.' | '-')));
        name.push(if valid { ch } else { '_' });
    }
    if name.is_empty() {
        name.push_str("column");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::{super::Column, *};

    fn result() -> Grid {
        let columns = ["ID", "Name & label", "Name + label", "Created"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| Column {
                name: name.into(),
                data_type: match index {
                    0 => "NUMBER",
                    3 => "DATE",
                    _ => "VARCHAR2",
                }
                .into(),
            })
            .collect();
        Grid {
            title: "Query Result".into(),
            columns,
            rows: vec![
                vec![
                    Cell::Number("123456789012345678901234567890123456789".into()),
                    Cell::Text("D'A<&".into()),
                    Cell::Text("line\nnext".into()),
                    Cell::Text("2026-11-30T16:07:02".into()),
                ],
                vec![
                    Cell::Number("2".into()),
                    Cell::Null,
                    Cell::Text("\"quoted\"".into()),
                    Cell::Null,
                ],
            ],
            more: None,
        }
    }

    #[test]
    fn selected_format_preserves_quotes_dates_and_exact_numbers() {
        let grid = result();
        let view = GridView::new(&grid, false);
        let area = GridArea {
            rows: 0..2,
            columns: 1..4,
        };
        let inserts = view.export(&area, GridFormat::SqlInserts, false).unwrap();
        assert!(inserts.contains("\"Name & label\", \"Name + label\", \"Created\""));
        assert!(inserts.contains("'D''A<&'"));
        assert!(inserts.contains("TO_DATE('2026-11-30T16:07:02'"));
        assert!(inserts.contains("VALUES (NULL, '\"quoted\"', NULL)"));
        assert!(!inserts.contains("123456789"));
        let expression = view
            .export(&view.area(), GridFormat::SqlExpression, false)
            .unwrap();
        assert!(expression.contains("\"ID\" = 123456789012345678901234567890123456789"));
        assert!(expression.contains("\"Name & label\" IS NULL"));
    }

    #[test]
    fn xml_attributes_are_unique_and_transposed_tsv_has_visual_row_labels() {
        let grid = result();
        let view = GridView::new(&grid, false);
        let text = view
            .export(&view.area(), GridFormat::XmlAttributes, true)
            .unwrap();
        let xml = roxmltree::Document::parse(&text).unwrap();
        let row = xml.root_element().first_element_child().unwrap();
        assert_eq!(row.attribute("Name___label"), Some("D'A<&"));
        assert_eq!(row.attribute("Name___label_2"), Some("line\nnext"));
        let view = GridView::new(&grid, true);
        let area = GridArea {
            rows: 1..3,
            columns: 0..2,
        };
        let tsv = view.export(&area, GridFormat::Tsv, true).unwrap();
        assert_eq!(
            tsv,
            "Name & label\tD'A<&\t\nName + label\t\"line\nnext\"\t\"\"\"quoted\"\"\""
        );
        assert!(view.export(&area, GridFormat::SqlInserts, true).is_err());
    }
}
