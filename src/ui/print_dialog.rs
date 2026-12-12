use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

use eframe::egui::{self, Context, TextureHandle, Ui};

use crate::{
    printing::{
        self, PaperSize, PreparedPrint, PreviewImage, PrintError, PrintJob, PrintMetadata,
        PrintSettings, PrintSource, PrintTable, Printer,
    },
    script, workspace,
};

use super::{Action, App, Document};

const PREVIEW_EDGE: u16 = 1200;
const PREVIEW_HEIGHT: f32 = 580.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PrintTarget {
    Worksheet,
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PrintMode {
    Setup,
    Preview,
    Print,
}

pub(super) struct PrintDialog {
    target: PrintTarget,
    mode: PrintMode,
    document_id: u64,
    settings: PrintSettings,
    selection: bool,
    can_select: bool,
    prepared: Option<Box<PreparedPrint>>,
    pending: Option<Receiver<Update>>,
    preview: Option<TextureHandle>,
    page: usize,
    first_page: usize,
    last_page: usize,
    copies: u16,
    printers: Vec<Printer>,
    printer: Option<usize>,
    status: String,
}

enum Content {
    Worksheet { text: String, first_line: usize },
    Grid(PrintTable),
}

impl Content {
    fn source(&self) -> PrintSource<'_> {
        match self {
            Self::Worksheet { text, first_line } => PrintSource::Worksheet {
                text,
                first_line: *first_line,
                tab_width: super::editor::TAB_WIDTH,
            },
            Self::Grid(table) => PrintSource::Grid(table),
        }
    }
}

enum Update {
    Prepared {
        document: Result<Box<PreparedPrint>, PrintError>,
        printers: Option<Result<Vec<Printer>, PrintError>>,
    },
    Preview {
        document: Box<PreparedPrint>,
        image: Result<PreviewImage, PrintError>,
    },
    Finished {
        document: Box<PreparedPrint>,
        result: Result<String, String>,
        submitted: bool,
    },
}

enum Command {
    Close,
    SaveSetup,
    Prepare,
    Navigate(usize),
    SavePdf,
    Submit,
}

impl App {
    pub(super) fn print_menu(&mut self, ui: &mut Ui, target: PrintTarget) {
        self.menu_entries(
            ui,
            &ui.ctx().clone(),
            &[
                ("Print Setup…", Action::Print(target, PrintMode::Setup)),
                ("Print Preview", Action::Print(target, PrintMode::Preview)),
                ("Print…", Action::Print(target, PrintMode::Print)),
            ],
        );
    }

    pub(super) fn open_print_dialog(
        &mut self,
        context: &Context,
        target: PrintTarget,
        mode: PrintMode,
    ) {
        if self.print_dialog.is_some() {
            return;
        }
        if matches!(target, PrintTarget::Grid) {
            let (index, ids) = self.document().results.print_lobs();
            if !ids.is_empty() {
                self.load_lob_previews(ids, super::panels::LobAction::print(index, mode));
                return;
            }
        }
        let document = self.document();
        let can_select = match target {
            PrintTarget::Worksheet => worksheet_selection(document).is_some(),
            PrintTarget::Grid => true,
        };
        let mut dialog = PrintDialog {
            target,
            mode,
            document_id: document.id,
            settings: self.preferences.settings.printing.clone(),
            selection: false,
            can_select,
            prepared: None,
            pending: None,
            preview: None,
            page: 1,
            first_page: 1,
            last_page: 1,
            copies: 1,
            printers: Vec::new(),
            printer: None,
            status: String::new(),
        };
        if mode != PrintMode::Setup {
            dialog.prepare(context, document, mode == PrintMode::Print);
        }
        self.print_dialog = Some(dialog);
    }

    pub(super) fn collect_print_events(&mut self, context: &Context) {
        let Some(dialog) = &mut self.print_dialog else {
            return;
        };
        if let Some(notice) = dialog.collect(context) {
            self.notice(notice);
            self.print_dialog = None;
        }
    }

    pub(super) fn show_print_dialog(&mut self, context: &Context) {
        let Some(mut dialog) = self.print_dialog.take() else {
            return;
        };
        let Some(source) = self
            .documents
            .iter()
            .find(|doc| doc.id == dialog.document_id)
        else {
            return;
        };
        let command = dialog.show(context, source.name());
        match command {
            Some(Command::Close) => return,
            Some(Command::SaveSetup) => {
                self.preferences.settings.printing = dialog.settings;
                self.persist_preferences();
                return;
            }
            Some(Command::Prepare) => dialog.prepare(context, source, false),
            Some(Command::Navigate(page)) => dialog.navigate(context, page),
            Some(Command::SavePdf) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("PDF", &["pdf"])
                    .set_file_name("SQLTools.pdf")
                    .save_file()
                {
                    dialog.save_pdf(context, path);
                }
            }
            Some(Command::Submit) => dialog.submit(context),
            None => {}
        }
        self.print_dialog = Some(dialog);
    }
}

impl PrintDialog {
    fn show(&mut self, context: &Context, title: &str) -> Option<Command> {
        let busy = self.pending.is_some();
        let mut command = None;
        let modal = egui::Modal::new(egui::Id::unique("print-dialog")).show(context, |ui| {
            ui.heading(match self.mode {
                PrintMode::Setup => "Print Setup",
                PrintMode::Preview => "Print Preview",
                PrintMode::Print => "Print",
            });
            if self.mode == PrintMode::Setup {
                settings_controls(ui, &mut self.settings);
            } else {
                ui.label(title);
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Content");
                        let changed = ui.radio_value(&mut self.selection, false, "All").changed()
                            | ui.add_enabled_ui(self.can_select, |ui| {
                                ui.radio_value(&mut self.selection, true, "Selection")
                            })
                            .inner
                            .changed();
                        if changed {
                            command = Some(Command::Prepare);
                        }
                    });
                });
                match self.mode {
                    PrintMode::Preview => self.preview_controls(ui, &mut command),
                    PrintMode::Print => self.printer_controls(ui),
                    PrintMode::Setup => {}
                }
            }
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(&self.status);
                });
            } else if !self.status.is_empty() {
                ui.label(&self.status);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if self.mode == PrintMode::Setup && ui.button("OK").clicked() {
                    command = Some(Command::SaveSetup);
                }
                if self.mode != PrintMode::Setup
                    && ui
                        .add_enabled(
                            !busy && self.prepared.is_some(),
                            egui::Button::new("Save PDF…"),
                        )
                        .clicked()
                {
                    command = Some(Command::SavePdf);
                }
                if self.mode == PrintMode::Print
                    && ui
                        .add_enabled(self.can_submit(), egui::Button::new("Print"))
                        .clicked()
                {
                    command = Some(Command::Submit);
                }
                if ui.add_enabled(!busy, egui::Button::new("Close")).clicked() {
                    command = Some(Command::Close);
                }
            });
        });
        if !busy && modal.should_close() {
            return Some(Command::Close);
        }
        command
    }

    fn preview_controls(&self, ui: &mut Ui, command: &mut Option<Command>) {
        ui.horizontal(|ui| {
            let ready = self.prepared.is_some() && self.pending.is_none();
            if ui
                .add_enabled(ready && self.page > 1, egui::Button::new("Previous Page"))
                .clicked()
            {
                *command = Some(Command::Navigate(self.page - 1));
            }
            ui.label(format!("Page {} of {}", self.page, self.last_page));
            if ui
                .add_enabled(
                    ready && self.page < self.last_page,
                    egui::Button::new("Next Page"),
                )
                .clicked()
            {
                *command = Some(Command::Navigate(self.page + 1));
            }
        });
        if let Some(preview) = &self.preview {
            let available = ui.input(|input| input.content_rect().size());
            let max_size = egui::vec2(
                (available.x - 60.0).clamp(160.0, 900.0),
                (available.y - 200.0).clamp(140.0, PREVIEW_HEIGHT),
            );
            let size = preview.resolution_vec2();
            let scale = (max_size.x / size.x).min(max_size.y / size.y);
            ui.image((preview.id(), size * scale));
        }
    }

    fn printer_controls(&mut self, ui: &mut Ui) {
        if self.printers.is_empty() && self.pending.is_none() {
            ui.label("No printers available.");
        }
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            let printer_name = self
                .printer
                .and_then(|index| self.printers.get(index))
                .map_or("Select Printer", |printer| &printer.name);
            egui::ComboBox::from_label("Printer")
                .selected_text(printer_name)
                .show_ui(ui, |ui| {
                    for (index, printer) in self.printers.iter().enumerate() {
                        ui.selectable_value(&mut self.printer, Some(index), &printer.name);
                    }
                });
            let pages = self
                .prepared
                .as_deref()
                .map_or(1, PreparedPrint::page_count);
            ui.horizontal(|ui| {
                ui.label("Pages");
                ui.add(egui::DragValue::new(&mut self.first_page).range(1..=pages));
                ui.label("to");
                ui.add(egui::DragValue::new(&mut self.last_page).range(1..=pages));
                ui.label(format!("of {pages}"));
                ui.label("Copies");
                ui.add(egui::DragValue::new(&mut self.copies).range(1..=999));
            });
        });
    }

    fn can_submit(&self) -> bool {
        self.pending.is_none()
            && self.printer.is_some()
            && self.prepared.is_some()
            && self.first_page <= self.last_page
    }

    fn prepare(&mut self, context: &Context, document: &Document, list_printers: bool) {
        self.prepared = None;
        self.preview = None;
        self.page = 1;
        let content = match self.target {
            PrintTarget::Worksheet => {
                let (text, first_line) = if self.selection {
                    let Some(selection) = worksheet_selection(document) else {
                        self.status = "Select text in the worksheet to print it.".into();
                        return;
                    };
                    selection
                } else {
                    (document.sheet.text.clone(), 1)
                };
                Content::Worksheet { text, first_line }
            }
            PrintTarget::Grid => match document.results.print_table(self.selection) {
                Ok(table) => Content::Grid(table),
                Err(error) => {
                    self.status = error.to_string();
                    return;
                }
            },
        };
        let settings = self.settings.clone();
        let title = document.name().to_owned();
        self.start(context, "Preparing pages…", move || Update::Prepared {
            document: printing::prepare(content.source(), &settings, &PrintMetadata::now(title))
                .map(Box::new),
            printers: list_printers.then(printing::printers),
        });
    }

    fn navigate(&mut self, context: &Context, page: usize) {
        let Some(document) = self.prepared.take() else {
            return;
        };
        self.page = page;
        self.start(context, "Rendering preview…", move || Update::Preview {
            image: document.preview(page - 1, PREVIEW_EDGE),
            document,
        });
    }

    fn save_pdf(&mut self, context: &Context, path: PathBuf) {
        let Some(document) = self.prepared.take() else {
            return;
        };
        self.start(context, "Saving PDF…", move || Update::Finished {
            result: workspace::write_atomic(&path, document.pdf())
                .map(|()| format!("Saved {}", path.display()))
                .map_err(|error| format!("Could not save the PDF. {error}")),
            document,
            submitted: false,
        });
    }

    fn submit(&mut self, context: &Context) {
        if !self.can_submit() {
            return;
        }
        let Some(printer) = self.printer.and_then(|index| self.printers.get(index)) else {
            return;
        };
        let job = PrintJob {
            printer: printer.name.clone(),
            copies: self.copies,
            pages: self.first_page..=self.last_page,
        };
        let Some(document) = self.prepared.take() else {
            return;
        };
        self.start(context, "Sending to printer…", move || Update::Finished {
            result: printing::submit(&document, &job)
                .map(|()| "Sent to the printer queue.".to_owned())
                .map_err(|error| error.to_string()),
            document,
            submitted: true,
        });
    }

    fn start(
        &mut self,
        context: &Context,
        status: &str,
        task: impl FnOnce() -> Update + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let wake = context.clone();
        self.status = status.into();
        match thread::Builder::new()
            .name("sqltools-print".into())
            .spawn(move || {
                let _ = tx.send(task());
                wake.request_repaint();
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(error) => self.status = format!("Could not start the print worker. {error}"),
        }
    }

    fn collect(&mut self, context: &Context) -> Option<String> {
        let update = match self.pending.as_ref()?.try_recv() {
            Ok(update) => update,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.status = "The print worker stopped.".into();
                return None;
            }
        };
        self.pending = None;
        self.status.clear();
        match update {
            Update::Prepared { document, printers } => {
                if let Some(printers) = printers {
                    match printers {
                        Ok(printers) => {
                            self.printer = printers.iter().position(|printer| printer.is_default);
                            if self.printer.is_none() && !printers.is_empty() {
                                self.printer = Some(0);
                            }
                            self.printers = printers;
                        }
                        Err(error) => self.status = error.to_string(),
                    }
                }
                match document {
                    Ok(document) => {
                        self.first_page = 1;
                        self.last_page = document.page_count();
                        self.prepared = Some(document);
                        if self.mode == PrintMode::Preview {
                            self.navigate(context, 1);
                        }
                    }
                    Err(error) => self.status = error.to_string(),
                }
            }
            Update::Preview { document, image } => {
                self.prepared = Some(document);
                match image {
                    Ok(image) => {
                        self.preview = Some(context.load_texture(
                            "print-preview",
                            egui::ColorImage::from_rgba_unmultiplied(
                                [image.width, image.height],
                                &image.rgba,
                            ),
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                    Err(error) => {
                        self.preview = None;
                        self.status = error.to_string();
                    }
                }
            }
            Update::Finished {
                document,
                result,
                submitted,
            } => {
                self.prepared = Some(document);
                match result {
                    Ok(notice) if submitted => return Some(notice),
                    Ok(notice) | Err(notice) => self.status = notice,
                }
            }
        }
        None
    }
}

fn worksheet_selection(document: &Document) -> Option<(String, usize)> {
    let text = &document.sheet.text;
    let editor = &document.editor;
    if let (Some(selection), Some(line)) = (
        editor.column_selection_text(text),
        editor.column_selection_line(),
    ) {
        return Some((selection, line));
    }
    let start = script::char_to_byte(text, editor.selection.start);
    let end = script::char_to_byte(text, editor.selection.end);
    (start < end).then(|| {
        let first_line = text[..start].bytes().filter(|&byte| byte == b'\n').count() + 1;
        (text[start..end].to_owned(), first_line)
    })
}

fn settings_controls(ui: &mut Ui, settings: &mut PrintSettings) {
    egui::ComboBox::from_label("Paper")
        .selected_text(settings.paper.label())
        .show_ui(ui, |ui| {
            for paper in PaperSize::ALL {
                ui.selectable_value(&mut settings.paper, paper, paper.label());
            }
        });
    ui.horizontal(|ui| {
        ui.radio_value(&mut settings.landscape, false, "Portrait");
        ui.radio_value(&mut settings.landscape, true, "Landscape");
    });
    egui::Grid::new("print-margins").show(ui, |ui| {
        for (title, margin) in [
            ("Left margin", &mut settings.margins.left_mm),
            ("Right margin", &mut settings.margins.right_mm),
            ("Top margin", &mut settings.margins.top_mm),
            ("Bottom margin", &mut settings.margins.bottom_mm),
        ] {
            ui.label(title);
            ui.add(egui::DragValue::new(margin).range(0.0..=80.0).suffix(" mm"));
            ui.end_row();
        }
    });
    ui.horizontal(|ui| {
        ui.label("Font size");
        ui.add(
            egui::DragValue::new(&mut settings.font_size)
                .range(6.0..=32.0)
                .suffix(" pt"),
        );
    });
    let help = "&F file, &p page, &P pages, &d date, &D long date, &t time, &T 24-hour time, &b column, && ampersand";
    ui.horizontal(|ui| {
        ui.label("Header").on_hover_text(help);
        ui.text_edit_singleline(&mut settings.header);
    });
    ui.horizontal(|ui| {
        ui.label("Footer").on_hover_text(help);
        ui.text_edit_singleline(&mut settings.footer);
    });
    ui.checkbox(&mut settings.line_numbers, "Worksheet Line Numbers");
    ui.checkbox(&mut settings.monochrome, "Black and White");
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn worksheet_selection_uses_original_unicode_positions_and_line_numbers() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let document = app.document_mut();
        document.sheet.text = "é\r\nSELECT '☃' FROM dual;\r\n".to_owned();
        document.editor.selection = 3..13;
        assert_eq!(
            worksheet_selection(document),
            Some(("SELECT '☃'".into(), 2)),
        );
        document.editor.selection = 0..0;
        assert!(worksheet_selection(document).is_none());
    }

    #[test]
    fn worksheet_print_preview_and_pdf_save_use_the_same_prepared_document() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.new_document(
            "SELECT 'São Paulo' FROM dual;".into(),
            Some("Worksheet".into()),
        );
        app.open_print_dialog(&context, PrintTarget::Worksheet, PrintMode::Preview);
        let wait = |app: &mut App| {
            let until = Instant::now() + Duration::from_secs(10);
            while app
                .print_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.pending.is_some())
            {
                assert!(Instant::now() < until, "print worker did not finish");
                app.collect_print_events(&context);
                thread::sleep(Duration::from_millis(2));
            }
        };
        wait(&mut app);
        let dialog = app.print_dialog.as_mut().unwrap();
        assert!(dialog.preview.is_some(), "{}", dialog.status);
        let original = dialog.prepared.as_ref().unwrap().pdf().to_vec();
        assert!(original.starts_with(b"%PDF"));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("worksheet.pdf");
        dialog.save_pdf(&context, path.clone());
        wait(&mut app);
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
}
