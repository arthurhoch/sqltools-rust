use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
    io,
    ops::Range,
};

use serde::{Deserialize, Serialize};

use super::{Cell, Grid};
use crate::oracle::quote_identifier;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum GridFormat {
    #[default]
    PlainText,
    Csv,
    Tsv,
    Json,
    XmlElements,
    XmlAttributes,
    Html,
    SqlValues,
    SqlExpression,
    SqlInList,
    SqlInserts,
}

impl GridFormat {
    pub const ALL: [Self; 11] = [
        Self::PlainText,
        Self::Csv,
        Self::Tsv,
        Self::Json,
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
            Self::Json => "JSON",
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
            Self::Json => "json",
            Self::XmlElements | Self::XmlAttributes => "xml",
            Self::Html => "html",
            Self::SqlValues | Self::SqlExpression | Self::SqlInList | Self::SqlInserts => "sql",
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct GridOutput<'a> {
    pub headers: bool,
    pub query: Option<&'a str>,
    pub table: Option<&'a str>,
}

#[derive(Serialize)]
struct JsonResult<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    columns: Option<Vec<Cow<'a, str>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    row_labels: Option<Vec<Cow<'a, str>>>,
    rows: Vec<Vec<JsonCell<'a>>>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum JsonCell<'a> {
    Null,
    Boolean(bool),
    Number(serde_json::Number),
    Text(&'a str),
}

fn with_text_metadata(data: String, options: GridOutput<'_>) -> String {
    if options.table.is_none() && options.query.is_none() {
        return data;
    }
    let mut output = String::new();
    if let Some(table) = options.table {
        for line in table.lines() {
            let _ = writeln!(output, "-- Table: {line}");
        }
    }
    if let Some(query) = options.query {
        output.push_str("-- Query:\n");
        for line in query.split_terminator(['\r', '\n']) {
            let _ = writeln!(output, "-- {line}");
        }
    }
    output.push_str(&data);
    output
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
    export_options: Option<&'a super::ExportOptions>,
    lob_values: Option<&'a HashMap<u64, Cell>>,
}

impl<'a> GridView<'a> {
    pub fn new(grid: &'a Grid, transposed: bool) -> Self {
        Self {
            grid,
            transposed,
            order: None,
            included: None,
            export_options: None,
            lob_values: None,
        }
    }

    pub(crate) fn configured(self, options: &'a super::ExportOptions) -> Self {
        Self {
            export_options: Some(options),
            ..self
        }
    }

    pub(crate) fn with_order(self, order: Option<&'a [usize]>) -> Self {
        Self { order, ..self }
    }

    pub(crate) fn with_lob_values(self, values: &'a HashMap<u64, Cell>) -> Self {
        Self {
            lob_values: Some(values),
            ..self
        }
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
        let cell = self.grid.rows.get(self.record(row)?)?.get(column)?;
        if let Cell::DeferredLob(lob) = cell
            && let Some(value) = self.lob_values.and_then(|values| values.get(&lob.id()))
        {
            return Some(value);
        }
        Some(cell)
    }

    pub fn header(self, column: usize) -> Cow<'a, str> {
        if self.transposed {
            Cow::Owned((column + 1).to_string())
        } else {
            if self.export_options.is_some_and(|o| o.lowercase) {
                return Cow::Owned(self.grid.columns[column].name.to_lowercase());
            }
            Cow::Borrowed(&self.grid.columns[column].name)
        }
    }

    pub fn row_label(self, row: usize) -> Cow<'a, str> {
        if self.transposed {
            if self.export_options.is_some_and(|o| o.lowercase) {
                return Cow::Owned(self.grid.columns[row].name.to_lowercase());
            }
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
        let headers = match format {
            GridFormat::Html
            | GridFormat::XmlAttributes
            | GridFormat::XmlElements
            | GridFormat::SqlInserts => true,
            GridFormat::Json => include_headers,
            _ => include_headers && !(area.rows.len() == 1 && area.columns.len() == 1),
        };
        self.export_with(
            area,
            format,
            GridOutput {
                headers,
                ..Default::default()
            },
        )
    }

    pub(crate) fn export_with(
        self,
        area: &GridArea,
        format: GridFormat,
        options: GridOutput<'_>,
    ) -> io::Result<String> {
        use GridFormat::*;
        let (rows, columns) = self.size();
        if area.rows.end > rows || area.columns.end > columns {
            return Err(io::Error::other("The result selection no longer exists."));
        }
        if area.columns.is_empty() && format != Json {
            return Ok(String::new());
        }
        if area.rows.clone().any(|row| {
            area.columns.clone().any(|column| {
                matches!(
                    self.cell(row, column),
                    Some(Cell::DeferredLob(_) | Cell::Preview(_))
                )
            })
        }) {
            return Err(io::Error::other(
                "The complete cell value is required for export.",
            ));
        }
        if self.included.is_some()
            && matches!(format, SqlValues | SqlExpression | SqlInList | SqlInserts)
        {
            return Err(io::Error::other(
                "Choose a rectangular selection for SQL output.",
            ));
        }
        match format {
            Json => self.json(area, options),
            PlainText => Ok(with_text_metadata(
                self.plain_text(area, options.headers),
                options,
            )),
            Csv | Tsv => self.delimited(area, options, if format == Csv { b',' } else { b'\t' }),
            Html => Ok(self.html(area, options)),
            XmlElements | XmlAttributes => Ok(self.xml(area, format == XmlAttributes, options)),
            SqlValues | SqlExpression | SqlInList | SqlInserts => self.sql(area, format, options),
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

    fn delimited(
        self,
        area: &GridArea,
        options: GridOutput<'_>,
        delimiter: u8,
    ) -> io::Result<String> {
        let standard = super::ExportOptions::default();
        let dialect = if delimiter == b',' {
            self.export_options.unwrap_or(&standard)
        } else {
            &standard
        };
        dialect.validate().map_err(io::Error::other)?;
        let mut writer = dialect
            .writer()
            .delimiter(if delimiter == b',' {
                dialect.delimiter as u8
            } else {
                delimiter
            })
            .flexible(options.table.is_some() || options.query.is_some())
            .from_writer(Vec::new());
        if let Some(table) = options.table {
            writer.write_record(["Table", &dialect.csv_text(table)])?;
        }
        if let Some(query) = options.query {
            writer.write_record(["Query", &dialect.csv_text(query)])?;
        }
        if options.headers && !self.transposed {
            writer.write_record(
                area.columns
                    .clone()
                    .map(|column| dialect.csv_text(&self.header(column)).into_owned()),
            )?;
        }
        for row in area.rows.clone() {
            let label = (options.headers && self.transposed).then(|| self.row_label(row));
            if let Some(label) = label {
                writer.write_field(dialect.csv_text(&label).as_bytes())?;
            }
            for col in area.columns.clone() {
                let value = self.value(row, col);
                if !dialect.prefix.is_empty() && matches!(self.cell(row, col), Some(Cell::Text(_)))
                {
                    writer.write_field(
                        dialect
                            .csv_text(&format!("{}{value}", dialect.prefix))
                            .as_bytes(),
                    )?;
                } else {
                    writer.write_field(dialect.csv_text(value).as_bytes())?;
                }
            }
            writer.write_record(None::<&[u8]>)?;
        }
        let mut bytes = writer.into_inner().map_err(|error| error.into_error())?;
        if delimiter == b'\t' && bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        String::from_utf8(bytes).map_err(io::Error::other)
    }

    pub(super) fn json_cell(self, row: usize, column: usize) -> JsonCell<'a> {
        match self.cell(row, column) {
            None | Some(Cell::Null) => JsonCell::Null,
            Some(Cell::Number(value)) => value
                .parse()
                .map_or(JsonCell::Text(value), JsonCell::Number),
            Some(Cell::Text(value))
                if self
                    .metadata(row, column)
                    .data_type
                    .eq_ignore_ascii_case("BOOLEAN") =>
            {
                if value.eq_ignore_ascii_case("true") {
                    JsonCell::Boolean(true)
                } else if value.eq_ignore_ascii_case("false") {
                    JsonCell::Boolean(false)
                } else {
                    JsonCell::Text(value)
                }
            }
            Some(cell) => JsonCell::Text(cell.text()),
        }
    }

    fn json(self, area: &GridArea, options: GridOutput<'_>) -> io::Result<String> {
        let rows: Vec<Vec<_>> = area
            .rows
            .clone()
            .map(|row| {
                area.columns
                    .clone()
                    .map(|column| self.json_cell(row, column))
                    .collect()
            })
            .collect();
        if !options.headers && options.query.is_none() && options.table.is_none() {
            return serde_json::to_string_pretty(&rows).map_err(io::Error::other);
        }
        let result = JsonResult {
            table: options.table,
            query: options.query,
            columns: options.headers.then(|| {
                area.columns
                    .clone()
                    .map(|column| self.header(column))
                    .collect()
            }),
            row_labels: (options.headers && self.transposed)
                .then(|| area.rows.clone().map(|row| self.row_label(row)).collect()),
            rows,
        };
        serde_json::to_string_pretty(&result).map_err(io::Error::other)
    }

    fn html(self, area: &GridArea, options: GridOutput<'_>) -> String {
        let mut out = String::from(
            "<!DOCTYPE html>\n<html lang=\"en\"><meta charset=\"utf-8\"><title>Query Result</title>\n<table>\n",
        );
        if let Some(table) = options.table {
            out.push_str("<caption>");
            markup(&mut out, table, false);
            out.push_str("</caption>\n");
        }
        if options.headers && !self.transposed {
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
            if options.headers && self.transposed {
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
        out.push_str("</table>\n");
        if let Some(query) = options.query {
            out.push_str("<pre>");
            markup(&mut out, query, false);
            out.push_str("</pre>\n");
        }
        out.push_str("</html>\n");
        out
    }

    fn xml(self, area: &GridArea, attributes: bool, options: GridOutput<'_>) -> String {
        let default = super::ExportOptions::default();
        let dialect = self
            .export_options
            .filter(|o| o.validate().is_ok())
            .unwrap_or(&default);
        let root = &dialect.xml_root;
        let record = &dialect.xml_record;
        let mut out = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<{root}>\n");
        for (tag, content) in [("table-name", options.table), ("query", options.query)] {
            if let Some(content) = content {
                let _ = write!(out, "  <{tag}>");
                markup(&mut out, content, false);
                let _ = writeln!(out, "</{tag}>");
            }
        }
        let mut used = BTreeSet::new();
        let names: Vec<_> = area
            .columns
            .clone()
            .map(|column| {
                let name = if self.transposed || !options.headers {
                    format!("Column-{}", column + 1)
                } else {
                    xml_name(&self.header(column))
                };
                let name = match dialect.field_case {
                    super::FieldCase::Lower => name.to_lowercase(),
                    super::FieldCase::Upper => name.to_uppercase(),
                    super::FieldCase::Header => name,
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
                let _ = write!(out, "  <{record}");
            } else {
                let _ = writeln!(out, "  <{record}>");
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
            if attributes {
                out.push_str("/>\n");
            } else {
                let _ = writeln!(out, "  </{record}>");
            }
        }
        let _ = writeln!(out, "</{root}>");
        out
    }

    fn sql(
        self,
        area: &GridArea,
        format: GridFormat,
        options: GridOutput<'_>,
    ) -> io::Result<String> {
        if area.rows.is_empty() {
            return Ok(String::new());
        }
        if self.transposed && format == GridFormat::SqlInserts {
            return Err(io::Error::other("Turn off Pivot to generate SQL INSERTs."));
        }
        let multiple = area.columns.len() > 1;
        let names = (format == GridFormat::SqlInList
            || format == GridFormat::SqlInserts && options.headers)
            .then(|| self.column_list(area));
        let table = options.table;
        let mut out = with_text_metadata(
            String::new(),
            GridOutput {
                table: if format == GridFormat::SqlInserts {
                    None
                } else {
                    table
                },
                ..options
            },
        );
        if format == GridFormat::SqlInserts {
            if table.is_none() {
                out.push_str("-- Replace target_table with the destination table.\n");
            }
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
                (GridFormat::SqlExpression | GridFormat::SqlInList, true) => {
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
                    let _ = write!(out, "INSERT INTO {}", table.unwrap_or("target_table"));
                    if let Some(names) = &names {
                        let _ = write!(out, " ({names})");
                    }
                    let _ = writeln!(out, "\n  VALUES ({});", values.join(", "));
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

    #[test]
    fn json_keeps_result_types_and_includes_only_requested_metadata() {
        let mut grid = result();
        grid.columns[2].name = grid.columns[1].name.clone();
        grid.columns[3].data_type = "BOOLEAN".into();
        grid.rows[0][3] = Cell::Text("true".into());
        let view = GridView::new(&grid, false);
        let area = view.area();
        let query = "select *\nfrom \"Example Schema\".items";
        let options = GridOutput {
            headers: true,
            query: Some(query),
            table: Some("\"Example Schema\".items"),
        };
        let text = view.export_with(&area, GridFormat::Json, options).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["query"], query);
        assert_eq!(json["table"], "\"Example Schema\".items");
        assert_eq!(json["columns"][1], json["columns"][2]);
        assert_eq!(
            json["rows"][0][0].to_string(),
            "123456789012345678901234567890123456789"
        );
        assert_eq!(json["rows"][0][2], "line\nnext");
        assert_eq!(json["rows"][0][3], true);
        assert!(json["rows"][1][1].is_null());

        let text = view.export(&area, GridFormat::Json, false).unwrap();
        let data: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(data, json["rows"]);
        let empty = GridArea {
            rows: 0..0,
            columns: 0..0,
        };
        assert_eq!(view.export(&empty, GridFormat::Json, false).unwrap(), "[]");
    }

    #[test]
    fn csv_quotes_query_metadata_and_inserts_use_the_requested_table_and_headers() {
        let grid = result();
        let view = GridView::new(&grid, false);
        let area = view.area();
        let query = "select id, \"Name & label\"\nfrom demo";
        let options = GridOutput {
            headers: true,
            query: Some(query),
            table: Some("HR.demo"),
        };
        let csv = view.export_with(&area, GridFormat::Csv, options).unwrap();
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(csv.as_bytes());
        let rows = reader.records().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(&rows[0], &["Table", "HR.demo"][..]);
        assert_eq!(&rows[1], &["Query", query][..]);
        assert_eq!(
            &rows[2],
            &["ID", "Name & label", "Name + label", "Created"][..]
        );

        let inserts = view
            .export_with(
                &area,
                GridFormat::SqlInserts,
                GridOutput {
                    headers: false,
                    ..options
                },
            )
            .unwrap();
        assert!(inserts.starts_with("-- Query:\n-- select id, \"Name & label\"\n-- from demo\n"));
        assert!(inserts.contains("INSERT INTO HR.demo\n  VALUES"));
        assert!(!inserts.contains("target_table"));
    }
}
