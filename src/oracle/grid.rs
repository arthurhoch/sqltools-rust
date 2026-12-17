mod file_export;
mod options;
mod output;
pub use file_export::GridFileExport;
pub(crate) use options::LobOptions;
pub use options::{ExportOptions, FieldCase};

pub(crate) use output::GridOutput;
pub use output::{GridArea, GridFormat, GridView};

use std::{
    collections::BTreeMap,
    fmt,
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
};

use base64::{Engine, engine::general_purpose::STANDARD};
use oracledb::{Cursor, Metadata, Row};

use super::{Result, check_cancel};

const CELL_LIMIT: usize = 128 * 1024;
const PAGE_LIMIT: usize = 4 * 1024 * 1024;
const RETAINED_LOBS: usize = 2_048;
const EXPIRED_LOB: &str = "This LOB preview expired. Run the query again to load its value.";
static NEXT_LOB: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, PartialEq, Eq)]
pub enum Cell {
    Null,
    Text(String),
    Number(String),
    Binary(String),
    Preview(String),
    DeferredLob(Arc<LobPreview>),
    Unsupported(String),
}

impl Cell {
    pub fn text(&self) -> &str {
        match self {
            Self::Null => "NULL",
            Self::DeferredLob(lob) => lob.preview().unwrap_or("LOB preview available"),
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
            Self::Preview(_) | Self::Unsupported(_) | Self::DeferredLob(_) => return None,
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

#[derive(Clone)]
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
            if row
                .iter()
                .any(|cell| matches!(cell, Cell::DeferredLob(_) | Cell::Preview(_)))
            {
                return Err(io::Error::other(
                    "The complete cell value is required for export.",
                ));
            }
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
    deferred_lobs: bool,
}

impl Fetch {
    pub(super) fn new(id: u64, title: String, cursor: Cursor, deferred_lobs: bool) -> Self {
        let columns = cursor.columns().iter().map(Column::from).collect();
        Self {
            id,
            title,
            columns,
            cursor,
            next: None,
            deferred_lobs,
        }
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }

    /// Use the first batch to estimate how many rows fit in the next network fetch.
    pub(super) fn tune_fetch_for_page(
        &mut self,
        page_rows: usize,
        first_rows: usize,
        first_bytes: usize,
    ) {
        self.cursor.set_fetch_array_size(fetch_rows_for_sample(
            page_rows,
            first_rows,
            first_bytes,
            self.columns.len(),
        ));
    }

    pub(super) fn page(
        &mut self,
        limit: usize,
        lobs: &mut LobPreviews,
        cancel: &AtomicBool,
    ) -> Result<Grid> {
        self.read_page(limit, None, true, lobs, cancel)
            .map(|(grid, _)| grid)
    }

    pub(super) fn read_page(
        &mut self,
        limit: usize,
        previous_bytes: Option<usize>,
        look_ahead: bool,
        lobs: &mut LobPreviews,
        cancel: &AtomicBool,
    ) -> Result<(Grid, usize)> {
        let limit = limit.clamp(1, 10_000);
        let mut rows = Vec::with_capacity(limit.min(512));
        let mut bytes = previous_bytes.unwrap_or_default();
        let mut more = false;
        while rows.len() <= limit {
            check_cancel(cancel)?;
            if !look_ahead && rows.len() == limit {
                more = true;
                break;
            }
            let row = match self.next.take() {
                Some(row) => row,
                None => match self.cursor.next().transpose()? {
                    Some(mut row) => (0..row.columns().len())
                        .map(|index| {
                            if self.deferred_lobs && is_lob(row.columns()[index].db_type()) {
                                lobs.defer(&mut row, index, cancel)
                            } else {
                                decode(&mut row, index, cancel)
                            }
                        })
                        .collect::<Result<Vec<_>>>()?,
                    None => break,
                },
            };
            let row_bytes = row.iter().map(|cell| cell.text().len()).sum::<usize>();
            if rows.len() == limit
                || ((previous_bytes.is_some() || !rows.is_empty())
                    && bytes + row_bytes > PAGE_LIMIT)
            {
                self.next = Some(row);
                more = true;
                break;
            }
            bytes += row_bytes;
            rows.push(row);
        }
        check_cancel(cancel)?;
        Ok((
            Grid {
                title: self.title.clone(),
                columns: self.columns.clone(),
                rows,
                more: more.then_some(self.id),
            },
            bytes,
        ))
    }
}

fn fetch_rows_for_sample(
    page_rows: usize,
    first_rows: usize,
    first_bytes: usize,
    columns: usize,
) -> u32 {
    const MAX_FETCH_ROWS: usize = 1_024;
    const FETCH_BYTE_TARGET: usize = 1024 * 1024;
    let row_bytes = first_bytes.div_ceil(first_rows) + columns * size_of::<Cell>();
    (page_rows + 1)
        .min(MAX_FETCH_ROWS)
        .min(FETCH_BYTE_TARGET / row_bytes.max(1))
        .max(1) as u32
}

#[cfg(test)]
#[test]
fn scalar_fetch_window_grows_for_narrow_rows_and_shrinks_for_wide_rows() {
    assert_eq!(fetch_rows_for_sample(1_000, 64, 64 * 8, 1), 1_001);
    assert_eq!(fetch_rows_for_sample(8, 4, 32, 1), 9);
    assert!((1..64).contains(&fetch_rows_for_sample(1_000, 64, 64 * 16_384, 2)));
    assert_eq!(fetch_rows_for_sample(1_000, 1, 2 * 1024 * 1024, 1), 1);
}

pub(super) fn is_lob(data_type: &oracledb::DbType) -> bool {
    [
        oracledb::DB_TYPE_CLOB,
        oracledb::DB_TYPE_NCLOB,
        oracledb::DB_TYPE_BLOB,
    ]
    .contains(&data_type)
}

/// Keeps a deferred value available while a result cell or cursor still owns it.
pub struct LobPreview {
    id: u64,
    released: mpsc::Sender<u64>,
    preview: OnceLock<String>,
}

impl LobPreview {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn preview(&self) -> Option<&str> {
        self.preview.get().map(String::as_str)
    }

    pub(crate) fn cache_preview(&self, text: String) {
        let _ = self.preview.set(text);
    }

    #[cfg(test)]
    pub(crate) fn fixture(id: u64) -> Arc<Self> {
        Arc::new(Self {
            id,
            released: mpsc::channel().0,
            preview: OnceLock::new(),
        })
    }
}

impl PartialEq for LobPreview {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for LobPreview {}

impl Drop for LobPreview {
    fn drop(&mut self) {
        let _ = self.released.send(self.id);
    }
}

pub(super) struct LobPreviews<T = oracledb::Lob> {
    locators: BTreeMap<u64, T>,
    release: mpsc::Sender<u64>,
    released: mpsc::Receiver<u64>,
    pub(super) options: LobOptions,
}

impl<T> Default for LobPreviews<T> {
    fn default() -> Self {
        let (release, released) = mpsc::channel();
        Self {
            options: LobOptions::default(),
            locators: BTreeMap::new(),
            release,
            released,
        }
    }
}

impl<T> LobPreviews<T> {
    fn track(&mut self, value: T) -> Cell {
        let id = NEXT_LOB.fetch_add(1, Ordering::Relaxed);
        self.locators.insert(id, value);
        Cell::DeferredLob(Arc::new(LobPreview {
            id,
            released: self.release.clone(),
            preview: OnceLock::new(),
        }))
    }

    pub(super) fn reclaim(&mut self) -> bool {
        for id in self.released.try_iter() {
            self.locators.remove(&id);
        }
        !self.locators.is_empty()
    }
}

impl LobPreviews {
    fn defer(&mut self, row: &mut Row, index: usize, cancel: &AtomicBool) -> Result<Cell> {
        let Some(mut lob) = row.take::<Option<oracledb::Lob>>(index)? else {
            return Ok(Cell::Null);
        };
        if self.options.skip {
            return Ok(Cell::Unsupported("[LOB skipped]".into()));
        }
        self.reclaim();
        if self.locators.len() < RETAINED_LOBS
            && lob.get_size()? > self.options.eager_limit.clamp(255, 1_048_576)
        {
            Ok(self.track(lob))
        } else {
            read_lob(&mut lob, LobRead::Complete, cancel)
        }
    }

    pub(super) fn load(&mut self, id: u64, mode: LobRead, cancel: &AtomicBool) -> Result<Cell> {
        self.with_locator(id, |lob| read_lob(lob, mode, cancel))
    }

    fn with_locator<T>(
        &mut self,
        id: u64,
        read: impl FnOnce(&mut oracledb::Lob) -> Result<T>,
    ) -> Result<T> {
        self.reclaim();
        let lob = self
            .locators
            .get_mut(&id)
            .ok_or_else(|| super::Error::Input(EXPIRED_LOB.into()))?;
        match read(lob) {
            Err(super::Error::Database {
                code: 22275 | 22990,
                ..
            }) => {
                self.locators.remove(&id);
                Err(super::Error::Input(EXPIRED_LOB.into()))
            }
            result => result,
        }
    }

    pub(super) fn clear(&mut self) {
        self.locators.clear();
    }
}

pub(super) fn decode(row: &mut Row, index: usize, cancel: &AtomicBool) -> Result<Cell> {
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
    } else if is_lob(native) {
        return row
            .take::<Option<oracledb::Lob>>(index)?
            .map_or(Ok(Cell::Null), |mut lob| {
                read_lob(&mut lob, LobRead::Complete, cancel)
            });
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

#[derive(Clone, Copy, PartialEq)]
pub(super) enum LobRead {
    Preview,
    Complete,
}

fn read_lob(lob: &mut oracledb::Lob, mode: LobRead, cancel: &AtomicBool) -> Result<Cell> {
    let text = lob.db_type() != oracledb::DB_TYPE_BLOB;
    let mut bytes = Vec::new();
    read_lob_chunks(lob, cancel, |chunk| {
        bytes
            .try_reserve(chunk.len())
            .map_err(|_| super::Error::Driver("The LOB is too large to load into memory."))?;
        bytes.extend_from_slice(chunk);
        Ok(mode == LobRead::Complete || bytes.len() <= CELL_LIMIT)
    })?;
    if text {
        let value = String::from_utf8(bytes)
            .map_err(|_| super::Error::Driver("Oracle returned invalid text in a LOB."))?;
        Ok(if mode == LobRead::Preview {
            Cell::shortened(value)
        } else {
            Cell::Text(value)
        })
    } else if mode == LobRead::Preview {
        Ok(binary(bytes))
    } else {
        Ok(Cell::Binary(STANDARD.encode(bytes)))
    }
}

fn read_lob_chunks(
    lob: &mut oracledb::Lob,
    cancel: &AtomicBool,
    mut consume: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    check_cancel(cancel)?;
    lob.seek(SeekFrom::Start(0)).map_err(lob_io_error)?;
    let size = lob.get_size()?;
    let chunk_bytes = if lob.db_type() == oracledb::DB_TYPE_BLOB {
        size
    } else {
        size.saturating_mul(3)
    };
    let mut buffer = vec![0; chunk_bytes.clamp(4, 96 * 1024)];
    loop {
        check_cancel(cancel)?;
        let read = lob.read(&mut buffer).map_err(lob_io_error)?;
        if read == 0 || !consume(&buffer[..read])? {
            return Ok(());
        }
    }
}

fn lob_io_error(error: io::Error) -> super::Error {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        return super::Error::Driver("Oracle returned an incomplete LOB. Run the query again.");
    }
    error
        .downcast::<oracledb::Error>()
        .map_or_else(|error| oracledb::Error::from(error).into(), Into::into)
}

#[cfg(test)]
mod deferred_lob_tests {
    use super::*;

    #[test]
    fn discarded_cells_release_their_locators_and_live_results_keep_theirs() {
        let mut previews = LobPreviews::default();
        let other_sheet = previews.track(1);
        let previous: Vec<_> = (1..RETAINED_LOBS).map(|i| previews.track(i)).collect();
        let visible = previous[0].clone();
        assert_eq!(previews.locators.len(), RETAINED_LOBS);
        drop(previous);
        assert!(previews.reclaim());
        assert_eq!(previews.locators.len(), 2);
        let replacement = previews.track(3);
        drop((visible, other_sheet, replacement));
        assert!(!previews.reclaim());
    }
}
