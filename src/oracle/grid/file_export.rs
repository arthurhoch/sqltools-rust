use super::{Cell, Grid, GridArea, GridFormat, GridView, LobPreviews, read_lob_chunks};
use crate::{
    oracle::{Error, Result, check_cancel},
    workspace,
};
use base64::{engine::general_purpose::STANDARD, write::EncoderWriter};
use std::{
    io::{self, BufWriter, Write},
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

pub struct GridFileExport {
    pub path: PathBuf,
    pub grid: Arc<Grid>,
    pub format: GridFormat,
    pub area: GridArea,
    pub headers: bool,
    pub transposed: bool,
    pub order: Option<Arc<[usize]>>,
    pub included: Option<Box<dyn Fn(usize, usize) -> bool + Send>>,
    pub query: Option<String>,
    pub table: Option<String>,
}

impl GridFileExport {
    pub(in crate::oracle) fn write(
        &self,
        lobs: &mut LobPreviews,
        cancel: &AtomicBool,
        progress: impl Fn(usize, usize),
    ) -> Result<()> {
        let mask = |r, c| self.included.as_ref().is_none_or(|includes| includes(r, c));
        let view = GridView::new(&self.grid, self.transposed)
            .with_order(self.order.as_deref())
            .with_mask(&mask);
        let (rows, columns) = view.size();
        if self.area.rows.end > rows || self.area.columns.end > columns {
            return Err(Error::Input(
                "The result selection no longer exists.".into(),
            ));
        }
        if !matches!(self.format, GridFormat::Csv | GridFormat::Json) {
            return Err(Error::Input(
                "Select CSV or JSON for streaming export.".into(),
            ));
        }
        workspace::write_atomic_checked(
            &self.path,
            |file| {
                let mut out = BufWriter::new(file);
                let total = self.area.rows.len();
                progress(0, total);
                let json = self.format == GridFormat::Json;
                let envelope =
                    json && (self.headers || self.table.is_some() || self.query.is_some());
                if json {
                    if envelope {
                        self.json_header(&mut out, view, cancel)?;
                    }
                    out.write_all(b"[")?;
                } else {
                    if self.area.columns.is_empty() {
                        return Ok(());
                    }
                    self.csv_header(&mut out, view)?;
                }
                let mut last_progress = Instant::now();
                for (index, row) in self.area.rows.clone().enumerate() {
                    check_cancel(cancel)?;
                    if json {
                        if index > 0 {
                            out.write_all(b",")?;
                        }
                        out.write_all(b"\n  [")?;
                    } else if self.headers && self.transposed {
                        csv_field(&mut out, &view.row_label(row), false)?;
                        out.write_all(b",")?;
                    }
                    for col in self.area.columns.clone() {
                        check_cancel(cancel)?;
                        if col != self.area.columns.start {
                            out.write_all(b",")?;
                        }
                        match view.cell(row, col) {
                            Some(Cell::DeferredLob(lob)) => lobs.with_locator(lob.id(), |lob| {
                                write_lob_field(&mut out, lob, json, cancel)
                            })?,
                            Some(Cell::Preview(_)) => {
                                return Err(Error::Input(
                                    "The complete cell value is required for export.".into(),
                                ));
                            }
                            _ if json => serde_json::to_writer(&mut out, &view.json_cell(row, col))
                                .map_err(io::Error::other)?,
                            cell => {
                                let value = match cell {
                                    None | Some(Cell::Null) => "",
                                    Some(cell) => cell.text(),
                                };
                                csv_field(
                                    &mut out,
                                    value,
                                    self.area.columns.len() == 1
                                        && !(self.headers && self.transposed),
                                )?;
                            }
                        }
                    }
                    if json {
                        out.write_all(b"]")?;
                    } else {
                        out.write_all(b"\n")?;
                    }
                    if last_progress.elapsed() >= Duration::from_millis(100) {
                        progress(index + 1, total);
                        last_progress = Instant::now();
                    }
                }
                if json {
                    out.write_all(if envelope { b"]}" } else { b"]" })?;
                }
                out.flush()?;
                progress(total, total);
                Ok(())
            },
            || check_cancel(cancel),
        )
    }

    fn csv_header(&self, out: &mut impl Write, view: GridView<'_>) -> Result<()> {
        let mut headers = csv::WriterBuilder::new().flexible(true).from_writer(out);
        for (label, value) in [("Table", &self.table), ("Query", &self.query)] {
            if let Some(value) = value {
                headers
                    .write_record([label, value])
                    .map_err(io::Error::from)?;
            }
        }
        if self.headers && !self.transposed {
            headers
                .write_record(
                    self.area
                        .columns
                        .clone()
                        .map(|col| view.header(col).into_owned()),
                )
                .map_err(io::Error::from)?;
        }
        headers.flush()?;
        Ok(())
    }

    fn json_header(
        &self,
        out: &mut impl Write,
        view: GridView<'_>,
        cancel: &AtomicBool,
    ) -> Result<()> {
        out.write_all(b"{")?;
        for (name, value) in [("table", &self.table), ("query", &self.query)] {
            if let Some(value) = value {
                write!(out, "\"{name}\":")?;
                serde_json::to_writer(&mut *out, value).map_err(io::Error::other)?;
                out.write_all(b",")?;
            }
        }
        if self.headers {
            for (label, range) in [
                ("columns", self.area.columns.clone()),
                ("row_labels", self.area.rows.clone()),
            ] {
                if label == "row_labels" && !self.transposed {
                    continue;
                }
                write!(out, "\"{label}\":[")?;
                for i in range.clone() {
                    check_cancel(cancel)?;
                    if i != range.start {
                        out.write_all(b",")?;
                    }
                    let name = if label == "columns" {
                        view.header(i)
                    } else {
                        view.row_label(i)
                    };
                    serde_json::to_writer(&mut *out, &name).map_err(io::Error::other)?;
                }
                out.write_all(b"],")?;
            }
        }
        out.write_all(b"\"rows\":")?;
        Ok(())
    }
}

fn write_lob_field(
    out: &mut impl Write,
    lob: &mut oracledb::Lob,
    json: bool,
    cancel: &AtomicBool,
) -> Result<()> {
    out.write_all(b"\"")?;
    if lob.db_type() == oracledb::DB_TYPE_BLOB {
        let mut encoder = EncoderWriter::new(&mut *out, &STANDARD);
        read_lob_chunks(lob, cancel, |bytes| {
            encoder.write_all(bytes)?;
            Ok(true)
        })?;
        encoder.finish()?;
    } else {
        read_lob_chunks(lob, cancel, |bytes| {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| Error::Driver("Oracle returned invalid LOB text."))?;
            if json {
                let escaped = serde_json::to_vec(text).map_err(io::Error::other)?;
                out.write_all(&escaped[1..escaped.len() - 1])?;
            } else {
                csv_quoted_content(out, text)?;
            }
            Ok(true)
        })?;
    }
    out.write_all(b"\"")?;

    Ok(())
}

fn csv_field(out: &mut impl Write, value: &str, single: bool) -> io::Result<()> {
    if value.contains([',', '"', '\n', '\r']) || (single && value.is_empty()) {
        out.write_all(b"\"")?;
        csv_quoted_content(out, value)?;
        out.write_all(b"\"")
    } else {
        out.write_all(value.as_bytes())
    }
}

fn csv_quoted_content(out: &mut impl Write, value: &str) -> io::Result<()> {
    for (i, part) in value.split('"').enumerate() {
        if i != 0 {
            out.write_all(b"\"\"")?;
        }
        out.write_all(part.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::{Column, GridOutput};
    use std::{fs, sync::atomic::Ordering};

    fn fixture(path: PathBuf) -> GridFileExport {
        let grid = Arc::new(Grid {
            title: "Grid".into(),
            columns: ["ID", "LABEL", "ENABLED"]
                .into_iter()
                .zip(["NUMBER", "VARCHAR2", "BOOLEAN"])
                .map(|(name, kind)| Column {
                    name: name.into(),
                    data_type: kind.into(),
                })
                .collect(),
            rows: vec![
                vec![
                    Cell::Number("1".into()),
                    Cell::Text("quoted,\n\"a\"".into()),
                    Cell::Text("true".into()),
                ],
                vec![
                    Cell::Number("2".into()),
                    Cell::Text(String::new()),
                    Cell::Null,
                ],
            ],
            more: None,
        });
        GridFileExport {
            area: GridView::new(&grid, false).area(),
            grid,
            path,
            format: GridFormat::Json,
            headers: true,
            transposed: false,
            order: Some(Arc::from([1, 0])),
            included: Some(Box::new(|r, c| r != 0 || c != 0)),
            table: Some("Example".into()),
            query: Some("sample, \"quoted\"".into()),
        }
    }

    #[test]
    fn streamed_files_match_grid_copy_for_order_mask_pivot_and_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = fixture(dir.path().join("result"));
        for format in [GridFormat::Json, GridFormat::Csv] {
            job.format = format;
            for pivot in [false, true] {
                job.transposed = pivot;
                let mask = |r, c| (job.included.as_ref().unwrap())(r, c);
                let view = GridView::new(&job.grid, pivot)
                    .with_order(job.order.as_deref())
                    .with_mask(&mask);
                job.area = view.area();
                job.write(
                    &mut LobPreviews::default(),
                    &AtomicBool::new(false),
                    |_, _| {},
                )
                .unwrap();
                let expected = view
                    .export_with(
                        &job.area,
                        format,
                        GridOutput {
                            headers: true,
                            query: job.query.as_deref(),
                            table: job.table.as_deref(),
                        },
                    )
                    .unwrap();
                let actual = fs::read_to_string(&job.path).unwrap();
                if format == GridFormat::Json {
                    let parse =
                        |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
                    assert_eq!(parse(&expected), parse(&actual));
                } else {
                    assert_eq!(expected, actual);
                }
            }
        }
    }

    #[test]
    fn cancellation_or_an_expired_locator_preserves_the_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = fixture(dir.path().join("result"));
        fs::write(&job.path, "previous").unwrap();
        let cancel = AtomicBool::new(false);
        let result = job.write(&mut LobPreviews::default(), &cancel, |written, total| {
            if written == total {
                cancel.store(true, Ordering::Release);
            }
        });
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(fs::read_to_string(&job.path).unwrap(), "previous");
        Arc::make_mut(&mut job.grid).rows[0][1] =
            Cell::DeferredLob(super::super::LobPreview::fixture(95));
        assert!(
            job.write(
                &mut LobPreviews::default(),
                &AtomicBool::new(false),
                |_, _| {}
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(job.path).unwrap(), "previous");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
