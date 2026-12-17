use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use eframe::egui::Context;

use crate::{
    oracle::{Cell, Grid},
    workspace,
};

use super::{App, LobAction, LobActionKind, OutputRequest, Transfer};

pub(in crate::ui) struct GridTransfer {
    request: OutputRequest,
    grid: Arc<Grid>,
    query: Option<String>,
}

impl GridTransfer {
    pub(super) fn new(request: OutputRequest, grid: Arc<Grid>, query: Option<String>) -> Self {
        Self {
            request,
            grid,
            query,
        }
    }

    pub(super) fn add_lob_values(&mut self, values: Vec<(u64, Cell)>) {
        self.request.lob_values.extend(values);
    }

    fn prepare(self, check_lobs: bool) -> io::Result<GridTransferEvent> {
        if check_lobs {
            let ids = self.request.deferred_lobs(&self.grid);
            if !ids.is_empty() {
                return Ok(GridTransferEvent::ReadLobs(Box::new(self), ids));
            }
        }
        let text = self
            .request
            .render_result(&self.grid, self.query.as_deref())?;
        match self.request.operation {
            Transfer::Copy => Ok(GridTransferEvent::Copy(text)),
            Transfer::Open => Ok(GridTransferEvent::Open(text)),
            Transfer::Export | Transfer::ExportAndOpen | Transfer::Preview => {
                let path = self
                    .request
                    .path
                    .ok_or_else(|| io::Error::other("Choose an export destination."))?;
                workspace::write_atomic(&path, text.as_bytes())
                    .map_err(|error| io::Error::other(format!("Export failed. {error}")))?;
                Ok(if matches!(self.request.operation, Transfer::Export) {
                    GridTransferEvent::Saved(path)
                } else {
                    GridTransferEvent::ReadyToOpen(path)
                })
            }
        }
    }
}

pub(in crate::ui) enum GridTransferEvent {
    ReadLobs(Box<GridTransfer>, Vec<u64>),
    Copy(String),
    Open(String),
    Saved(PathBuf),
    ReadyToOpen(PathBuf),
}

pub(in crate::ui) enum GridTransferJob {
    Working(Receiver<io::Result<GridTransferEvent>>),
    WaitingForOracle(Box<GridTransfer>, Vec<u64>),
}

impl App {
    pub(super) fn start_grid_transfer(
        &mut self,
        context: &Context,
        transfer: GridTransfer,
        check_lobs: bool,
    ) {
        let (send, receive) = mpsc::sync_channel(1);
        let wake = context.clone();
        match thread::Builder::new()
            .name("sqltools-grid-transfer".into())
            .spawn(move || {
                let _ = send.send(transfer.prepare(check_lobs));
                wake.request_repaint();
            }) {
            Ok(_) => {
                self.grid_transfer = Some(GridTransferJob::Working(receive));
                self.notice("Preparing results…");
            }
            Err(error) => self.notice(format!("Could not start result transfer. {error}")),
        }
    }

    pub(in crate::ui) fn collect_grid_transfer(&mut self, context: &Context) {
        let Some(job) = self.grid_transfer.take() else {
            return;
        };
        let event = match job {
            GridTransferJob::Working(receive) => match receive.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => {
                    self.grid_transfer = Some(GridTransferJob::Working(receive));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    Err(io::Error::other("The result transfer stopped."))
                }
            },
            GridTransferJob::WaitingForOracle(transfer, ids) => {
                Ok(GridTransferEvent::ReadLobs(transfer, ids))
            }
        };
        self.finish_grid_transfer(context, event);
    }

    pub(super) fn finish_grid_transfer(
        &mut self,
        context: &Context,
        event: io::Result<GridTransferEvent>,
    ) {
        match event {
            Ok(GridTransferEvent::ReadLobs(transfer, ids)) if self.job.is_some() => {
                self.grid_transfer = Some(GridTransferJob::WaitingForOracle(transfer, ids));
            }
            Ok(GridTransferEvent::ReadLobs(transfer, ids)) => {
                self.load_lob_previews(ids, LobAction(LobActionKind::Output(transfer)));
            }
            Ok(GridTransferEvent::Copy(text)) => {
                context.copy_text(text);
                self.notice("Results copied.");
            }
            Ok(GridTransferEvent::Open(text)) => {
                self.new_document(text, Some("Query Result".into()));
                self.notice("Results opened in a worksheet.");
            }
            Ok(GridTransferEvent::Saved(path)) => self.notice(format!("Saved {}", path.display())),
            Ok(GridTransferEvent::ReadyToOpen(path)) => self.open_grid_export(path),
            Err(error) => self.notice(error.to_string()),
        }
    }
}
