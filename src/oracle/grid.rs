mod output;

pub(crate) use output::GridOutput;
pub use output::{GridArea, GridFormat, GridView};

use std::{fmt, io::Read, sync::atomic::AtomicBool};

use base64::{Engine, engine::general_purpose::STANDARD};
use oracledb::{Cursor, Metadata, Row};

use super::{Result, check_cancel};

const CELL_LIMIT: usize = 128 * 1024;
const PAGE_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub enum Cell {
    Null,
    Text(String),
    Number(String),
    Binary(String),
    Preview(String),
    Unsupported(String),
}

impl Cell {
    pub fn text(&self) -> &str {
        match self {
            Self::Null => "NULL",
            Self::Text(text)
            | Self::Number(text)
            | Self::Binary(text)
            | Self::Preview(text)
            | Self::Unsupported(text) => text,
        }
    }

    pub fn sql(&self) -> Option<String> {
        Some(match self {
            Self::Null => "NULL".into(),
            Self::Number(number) => number.clone(),
            Self::Text(text) => oracledb::enquote_literal(text),
            Self::Binary(data) => {
                let bytes = STANDARD.decode(data).ok()?;
                let hex =
                    bytes
                        .iter()
                        .fold(String::with_capacity(bytes.len() * 2), |mut hex, byte| {
                            use std::fmt::Write as _;
                            let _ = write!(hex, "{byte:02X}");
                            hex
                        });
                format!("HEXTORAW('{hex}')")
            }
            Self::Preview(_) | Self::Unsupported(_) => return None,
        })
    }

    fn shortened(text: String) -> Self {
        if text.len() > CELL_LIMIT {
            return Self::Preview(format!(
                "{}…",
                &text[..text.floor_char_boundary(CELL_LIMIT)]
            ));
        }
        Self::Text(text)
    }
}

#[derive(Clone)]
pub struct Column {
    pub name: String,
    pub data_type: String,
}

impl From<&Metadata> for Column {
    fn from(metadata: &Metadata) -> Self {
        Self {
            name: metadata.name().into(),
            data_type: metadata.data_type(),
        }
    }
}

pub struct Grid {
    pub title: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
    pub more: Option<u64>,
}

impl Grid {
    pub fn text_bytes(&self) -> usize {
        self.rows
            .iter()
            .flatten()
            .map(|cell| cell.text().len())
            .sum()
    }

    pub fn text(&self, delimiter: u8) -> std::io::Result<String> {
        let mut writer = csv::WriterBuilder::new()
            .delimiter(delimiter)
            .from_writer(Vec::new());
        writer.write_record(self.columns.iter().map(|column| &column.name))?;
        for row in &self.rows {
            writer.write_record(
                row.iter()
                    .map(|cell| if *cell == Cell::Null { "" } else { cell.text() }),
            )?;
        }
        let bytes = writer.into_inner().map_err(|error| error.into_error())?;
        String::from_utf8(bytes).map_err(std::io::Error::other)
    }
}

pub(super) struct Fetch {
    id: u64,
    title: String,
    columns: Vec<Column>,
    cursor: Cursor,
    next: Option<Vec<Cell>>,
}

impl Fetch {
    pub(super) fn new(id: u64, title: String, cursor: Cursor) -> Self {
        let columns = cursor.columns().iter().map(Column::from).collect();
        Self {
            id,
            title,
            columns,
            cursor,
            next: None,
        }
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn page(&mut self, limit: usize, cancel: &AtomicBool) -> Result<Grid> {
        let limit = limit.clamp(1, 10_000);
        let mut rows = Vec::with_capacity(limit.min(512));
        let mut bytes = 0;
        while rows.len() <= limit {
            check_cancel(cancel)?;
            let row = match self.next.take() {
                Some(row) => row,
                None => match self.cursor.next().transpose()? {
                    Some(mut row) => (0..row.columns().len())
                        .map(|index| decode(&mut row, index))
                        .collect::<Result<Vec<_>>>()?,
                    None => break,
                },
            };
            let row_bytes = row.iter().map(|cell| cell.text().len()).sum::<usize>();
            if rows.len() == limit || (!rows.is_empty() && bytes + row_bytes > PAGE_LIMIT) {
                self.next = Some(row);
                break;
            }
            bytes += row_bytes;
            rows.push(row);
        }
        check_cancel(cancel)?;
        Ok(Grid {
            title: self.title.clone(),
            columns: self.columns.clone(),
            rows,
            more: self.next.as_ref().map(|_| self.id),
        })
    }
}

pub(super) fn decode(row: &mut Row, index: usize) -> Result<Cell> {
    use oracledb::*;
    let native = row.columns()[index].db_type();
    let value = if native == DB_TYPE_NUMBER || native == DB_TYPE_BINARY_INTEGER {
        row.take::<Option<String>>(index)?.map(Cell::Number)
    } else if native == DB_TYPE_RAW || native == DB_TYPE_LONG_RAW {
        row.take::<Option<Vec<u8>>>(index)?.map(binary)
    } else if native.is_date_type() {
        display::<OracleTimestamp>(row, index)?
    } else if native == DB_TYPE_BOOLEAN {
        display::<bool>(row, index)?
    } else if native == DB_TYPE_BINARY_FLOAT || native == DB_TYPE_BINARY_DOUBLE {
        row.take::<Option<f64>>(index)?.map(|value| {
            if value.is_finite() {
                Cell::Number(value.to_string())
            } else {
                Cell::Unsupported(value.to_string())
            }
        })
    } else if native == DB_TYPE_INTERVAL_DS {
        display::<OracleIntervalDS>(row, index)?
    } else if native == DB_TYPE_INTERVAL_YM {
        display::<OracleIntervalYM>(row, index)?
    } else if native == DB_TYPE_CLOB || native == DB_TYPE_NCLOB || native == DB_TYPE_BLOB {
        return lob(row, index, native != DB_TYPE_BLOB);
    } else if native == DB_TYPE_JSON {
        row.take::<Option<JsonValue>>(index)?
            .map(|json| Cell::shortened(format!("{json:?}")))
    } else {
        match row.take::<Option<String>>(index) {
            Ok(value) => value.map(Cell::shortened),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::UnsupportedConversion(..) | ErrorKind::UnsupportedDbType(..)
                ) =>
            {
                Some(Cell::Unsupported(format!(
                    "<{}>",
                    row.columns()[index].data_type()
                )))
            }
            Err(error) => return Err(error.into()),
        }
    };
    Ok(value.unwrap_or(Cell::Null))
}

fn display<'a, T: oracledb::FromDbValue<'a> + fmt::Display>(
    row: &'a Row,
    index: usize,
) -> Result<Option<Cell>> {
    Ok(row
        .get::<Option<T>>(index)?
        .map(|value| Cell::Text(value.to_string())))
}

fn binary(mut bytes: Vec<u8>) -> Cell {
    let preview = bytes.len() > CELL_LIMIT;
    bytes.truncate(CELL_LIMIT);
    let mut encoded = STANDARD.encode(bytes);
    if preview {
        encoded.push('…');
        Cell::Preview(encoded)
    } else {
        Cell::Binary(encoded)
    }
}

fn lob(row: &mut Row, index: usize, text: bool) -> Result<Cell> {
    let Some(lob) = row.take::<Option<oracledb::Lob>>(index)? else {
        return Ok(Cell::Null);
    };
    let mut bytes = Vec::new();
    lob.take((CELL_LIMIT + 4) as u64)
        .read_to_end(&mut bytes)
        .map_err(oracledb::Error::from)?;
    if text {
        Ok(Cell::shortened(
            String::from_utf8_lossy(&bytes).into_owned(),
        ))
    } else {
        Ok(binary(bytes))
    }
}
