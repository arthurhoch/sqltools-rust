use super::{App, GridFormat};
use std::{
    io,
    path::{Path, PathBuf},
};

pub(super) fn check_destination(path: &Path, format: GridFormat) -> io::Result<()> {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let matches = extension.eq_ignore_ascii_case(format.extension())
        || (format == GridFormat::Html && extension.eq_ignore_ascii_case("htm"));
    let file = path.file_name().and_then(|name| name.to_str());
    if !matches || file.is_none_or(|name| name.contains(':')) || !path.is_absolute() {
        return Err(io::Error::other(format!(
            "Choose a .{} file to open this export.",
            format.extension()
        )));
    }
    Ok(())
}

impl App {
    // Keep temporary files alive while another application is reading them.
    // A separate directory per instance avoids collisions with other worksheets and processes.
    pub(super) fn viewer_path(&mut self, format: GridFormat) -> io::Result<PathBuf> {
        let directory = match &self.viewer_directory {
            Some(dir) => dir,
            None => self
                .viewer_directory
                .insert(tempfile::Builder::new().prefix("sqltools-").tempdir()?),
        };
        Ok(directory.path().join(format!(
            "Result-{}.{}",
            uuid::Uuid::new_v4(),
            format.extension()
        )))
    }

    pub(in crate::ui) fn open_grid_export(&mut self, path: PathBuf) {
        match crate::ui::files::show_file_manager(&path, false) {
            Ok(()) => self.notice(format!("Sent {} to the default viewer.", path.display())),
            Err(error) => self.notice(format!(
                "Saved {}. Could not open the viewer. {error}",
                path.display()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::{Cell, Column, Grid, GridView};
    use crate::ui::panels::grid_transfer::{GridTransferEvent, GridTransferJob};
    use crate::ui::panels::query_grid::{GridState, Transfer};

    #[test]
    fn viewer_checks_extension_before_writing_and_keeps_explicit_exports() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("grid.html.exe");
        std::fs::write(&bad, "unchanged").unwrap();
        let good = dir.path().join("Report & history.HTM");
        let ctx = eframe::egui::Context::default();
        let mut app = App::initialize(&ctx, None, Vec::new());
        let grid = Grid {
            title: "sample".into(),
            columns: vec![Column {
                name: "ID".into(),
                data_type: "NUMBER".into(),
            }],
            rows: vec![vec![Cell::Number("7".into())]],
            more: None,
        };
        app.document_mut()
            .results
            .add_grid(grid.clone(), None, None);
        for destination in [&bad, &good] {
            let mut request = GridState::default().request(
                GridView::new(&grid, false),
                Transfer::ExportAndOpen,
                GridFormat::Html,
                true,
                false,
                false,
            );
            request.path = Some(destination.clone());
            app.perform_grid_output(&ctx, request);
            if destination == &bad {
                assert!(app.grid_transfer.is_none());
                assert_eq!(std::fs::read_to_string(&bad).unwrap(), "unchanged");
            }
        }
        let Some(GridTransferJob::Working(rx)) = app.grid_transfer.take() else {
            panic!("missing export")
        };
        let event = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap()
            .unwrap();
        assert!(matches!(event, GridTransferEvent::ReadyToOpen(path) if path == good));
        drop(app);
        assert!(good.is_file());
    }
}
