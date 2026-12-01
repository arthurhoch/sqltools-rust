mod dialogs;
mod editor;
mod files;
mod panels;

use std::{
    fs,
    path::PathBuf,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Color32, Context, Frame, Key, Modifiers, Panel, RichText, Ui, ViewportCommand,
};

use crate::{
    oracle::{self, Bind, Credentials, Event, ObjectRef, SessionInfo, Task, Transaction, Worker},
    script,
    workspace::{self, HistoryItem, Preferences, Worksheet, Workspace},
};

use dialogs::{ConnectDialog, FindDialog};
use editor::Editor;
use panels::{Browser, ResultTab, Results, SideTab};

pub(super) struct Document {
    id: u64,
    sheet: Worksheet,
    title: Option<String>,
    editor: Editor,
    results: Results,
}

impl Document {
    fn name(&self) -> &str {
        self.sheet.path.as_ref().map_or_else(
            || self.title.as_deref().unwrap_or("Untitled"),
            |_| self.sheet.title(),
        )
    }
}

struct Job {
    document: u64,
    fetching: Option<usize>,
    label: &'static str,
}

#[derive(Clone, Copy)]
enum Confirm {
    Close(usize),
    Exit,
    Disconnect,
    ReplaceConnection,
    OpenWorkspace,
    ClearWorkspace,
    Reload,
}

#[derive(Clone, Copy)]
enum Action {
    New,
    Open,
    Save,
    SaveAs,
    SaveAll,
    Close,
    Reload,
    Move,
    OpenWorkspace,
    SaveWorkspace,
    SaveWorkspaceAs,
    ClearWorkspace,
    QuickSave,
    QuickOpen,
    CopyWorkspace,
    PasteWorkspace,
    Exit,
    Connect,
    Disconnect,
    Ping,
    Commit,
    Rollback,
    ReadOnly,
    OutputOn,
    Stats,
    Run,
    Script,
    Explain,
    Cancel,
    Refresh,
    Extract,
    RecycleBin,
    Format,
    Comment,
    Duplicate,
    Upper,
    Lower,
    ToggleBookmark,
    NextBookmark,
    Find,
    GoTo,
    FindFiles,
    Complete,
    ShowSide(SideTab),
    ShowResults(ResultTab),
    Settings,
    About,
}

pub(super) struct App {
    pub(super) preferences: Preferences,
    storage: Option<PathBuf>,
    pub(super) documents: Vec<Document>,
    active: usize,
    next_id: u64,
    workspace_path: Option<PathBuf>,
    dirty_snapshot: bool,
    last_snapshot: Instant,
    output_status: String,
    worker: Option<Worker>,
    job: Option<Job>,
    pub(super) session: SessionInfo,
    connect: ConnectDialog,
    pending_credentials: Option<Credentials>,
    confirm: Option<Confirm>,
    allow_exit: bool,
    browser: Browser,
    show_browser: bool,
    show_results: bool,
    settings_open: bool,
    about_open: bool,
    find: FindDialog,
    jump: Option<usize>,
    pub(super) binds: Vec<(String, Bind)>,
    pub(super) file_search: Option<Receiver<Vec<(PathBuf, usize, String)>>>,
    pub(super) file_matches: Vec<(PathBuf, usize, String)>,
    pub(super) cell_view: Option<(String, String)>,
    refresh_after_connect: bool,
    paste_pending: bool,
}

impl App {
    pub fn new(context: &eframe::CreationContext<'_>, paths: Vec<PathBuf>) -> Self {
        let storage = workspace::config_directory();
        let preferences = storage
            .as_ref()
            .and_then(|path| fs::read(path.join("preferences.json")).ok())
            .and_then(|bytes| serde_json::from_slice::<Preferences>(&bytes).ok())
            .unwrap_or_default();
        apply_style(&context.egui_ctx, preferences.settings.dark_mode);
        let wake = context.egui_ctx.clone();
        let worker = Worker::start(move || wake.request_repaint());
        let (worker, status) = match worker {
            Ok(worker) => (Some(worker), "Ready".into()),
            Err(error) => (None, format!("Oracle worker could not start: {error}")),
        };
        let mut app = Self {
            preferences,
            storage,
            documents: Vec::new(),
            active: 0,
            next_id: 1,
            workspace_path: None,
            dirty_snapshot: false,
            last_snapshot: Instant::now(),
            output_status: status,
            worker,
            job: None,
            session: SessionInfo::default(),
            connect: ConnectDialog::default(),
            pending_credentials: None,
            confirm: None,
            allow_exit: false,
            browser: Browser::default(),
            show_browser: true,
            show_results: true,
            settings_open: false,
            about_open: false,
            find: FindDialog::default(),
            jump: None,
            binds: Vec::new(),
            file_search: None,
            file_matches: Vec::new(),
            cell_view: None,
            refresh_after_connect: false,
            paste_pending: false,
        };
        if paths.is_empty()
            && app.preferences.settings.autosave
            && let Some(path) = app.storage.as_ref().map(|base| base.join("autosave.json"))
            && let Ok(workspace) = Workspace::load(&path)
        {
            app.restore(workspace);
            app.output_status = "Workspace restored".into();
        }
        for path in paths {
            if path
                .extension()
                .is_some_and(|extension| extension == "sqltools-workspace")
            {
                app.open_workspace(path);
            } else {
                app.open_file(path, None);
            }
        }
        if app.documents.is_empty() {
            app.new_document(String::new(), None);
        }
        app
    }

    fn document(&self) -> &Document {
        &self.documents[self.active]
    }
    fn document_mut(&mut self) -> &mut Document {
        &mut self.documents[self.active]
    }

    pub(super) fn new_document(&mut self, text: String, title: Option<String>) {
        self.add_document(Worksheet::new(text), title);
    }

    pub(super) fn add_document(&mut self, sheet: Worksheet, title: Option<String>) {
        let id = self.next_id;
        self.next_id += 1;
        self.documents.push(Document {
            id,
            sheet,
            title,
            editor: Editor::default(),
            results: Results::default(),
        });
        self.active = self.documents.len() - 1;
        self.dirty_snapshot = true;
    }

    fn submit(&mut self, task: Task, label: &'static str) -> bool {
        if self.job.is_some() {
            self.output_status = "Oracle is busy.".into();
            return false;
        }
        let id = self.document().id;
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.submit(task, id))
        {
            self.job = Some(Job {
                document: id,
                fetching: None,
                label,
            });
            true
        } else {
            self.output_status = "Oracle worker is unavailable.".into();
            false
        }
    }

    fn connect_to(&mut self, credentials: Credentials) {
        let settings = &self.preferences.settings;
        if self.submit(
            Task::Connect {
                credentials,
                timeout: settings.timeout_seconds,
                dbms_output: settings.use_dbms_output,
            },
            "Connecting",
        ) {
            self.connect.open = false;
        }
    }

    fn collect_events(&mut self) {
        while let Some((id, event)) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.events.try_recv().ok())
        {
            let document = self.documents.iter().position(|document| document.id == id);
            match event {
                Event::Status(status) => {
                    self.refresh_after_connect |= status.connection.is_some()
                        && (status.connection != self.session.connection
                            || status.schema != self.session.schema);
                    if status.connection.is_none() {
                        self.browser.objects.clear();
                        self.browser.schemas.clear();
                        self.browser.details = None;
                    }
                    self.session = status;
                }
                Event::Grid(grid) => {
                    if let Some(index) = document {
                        let fetch = self
                            .job
                            .as_mut()
                            .filter(|job| job.document == id)
                            .and_then(|job| job.fetching.take());
                        self.documents[index].results.add_grid(grid, fetch);
                    }
                }
                Event::Plan(plan) => {
                    if let Some(index) = document {
                        let results = &mut self.documents[index].results;
                        results.plan = Some(plan);
                        results.tab = ResultTab::Plan;
                    }
                }
                Event::Output(message) => {
                    if let Some(index) = document {
                        self.documents[index].results.push_output(None, message);
                    }
                }
                Event::Error { line, message } => {
                    self.output_status = message.clone();
                    if let Some(index) = document {
                        let results = &mut self.documents[index].results;
                        results.push_output(line, message);
                        results.tab = ResultTab::Output;
                    }
                    self.show_results = true;
                }
                Event::History { sql, summary } => {
                    self.output_status = summary.clone();
                    if self.preferences.history.len() >= 250 {
                        self.preferences.history.remove(0);
                    }
                    self.preferences.history.push(HistoryItem {
                        time: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                        sql,
                        summary,
                    });
                    self.dirty_snapshot = true;
                }
                Event::Bindings(binds) => self.binds = binds,
                Event::Objects(objects) => {
                    self.browser.objects = objects;
                    self.browser.selected.clear();
                }
                Event::Schemas(schemas) => self.browser.schemas = schemas,
                Event::Object(details) => {
                    self.browser.details = Some(details);
                    self.browser.tab = SideTab::Viewer;
                    self.browser.details_tab = 0;
                    self.show_browser = true;
                }
                Event::Ddl { title, text } => self.new_document(text, Some(title)),
                Event::Finished => {
                    self.job = None;
                }
            }
        }
        if self.job.is_none() && std::mem::take(&mut self.refresh_after_connect) {
            self.browser.schema.clone_from(&self.session.schema);
            self.refresh_objects();
        }
    }

    fn refresh_objects(&mut self) {
        let schema = if self.browser.schema.trim().is_empty() {
            self.session.schema.clone()
        } else {
            self.browser.schema.trim().to_owned()
        };
        self.submit(
            Task::Objects {
                schema,
                filter: self.browser.filter.clone(),
                kind: self.browser.kind.clone(),
            },
            "Loading objects",
        );
    }

    fn execute_worksheet(&mut self, action: Action) {
        if self.job.is_some() {
            return;
        }
        let document = self.document();
        let text = &document.sheet.text;
        let selection = document.editor.selection.clone();
        let selected =
            script::char_to_byte(text, selection.start)..script::char_to_byte(text, selection.end);
        let (source, start_line) = if !selected.is_empty() {
            (
                &text[selected.clone()],
                text[..selected.start]
                    .bytes()
                    .filter(|&byte| byte == b'\n')
                    .count()
                    + 1,
            )
        } else if matches!(action, Action::Script) {
            (text.as_str(), 1)
        } else if let Some(statement) =
            script::at_cursor(text, script::char_to_byte(text, document.editor.caret))
        {
            (statement.text(text), statement.line)
        } else {
            self.output_status = "No SQL to execute.".into();
            return;
        };
        let task = if matches!(action, Action::Explain) {
            let statements = script::split(source);
            let [statement] = statements.as_slice() else {
                self.output_status = "Select one SQL statement to explain.".into();
                return;
            };
            if statement.command != script::Command::Sql {
                self.output_status = "Select one SQL statement to explain.".into();
                return;
            }
            Task::Explain(statement.text(source).into())
        } else {
            Task::Run {
                source: source.into(),
                start_line,
                rows: self.preferences.settings.row_limit,
                statistics: self.preferences.settings.session_statistics,
            }
        };
        let label = if matches!(action, Action::Explain) {
            "Getting plan"
        } else {
            "Executing"
        };
        if self.submit(task, label) {
            self.show_results = true;
            if !matches!(action, Action::Explain) {
                self.document_mut().results.begin_run();
            }
        }
    }

    fn notice(&mut self, message: impl Into<String>) {
        self.output_status = message.into();
    }

    fn action(&mut self, action: Action, context: &Context) {
        match action {
            Action::New => self.new_document(String::new(), None),
            Action::Open => self.choose_open(),
            Action::Save => {
                self.save_file(self.active, false);
            }
            Action::SaveAs => {
                self.save_file(self.active, true);
            }
            Action::SaveAll => {
                self.save_all();
            }
            Action::Close => self.ask_close(self.active),
            Action::Reload => {
                if self.document().sheet.modified {
                    self.confirm = Some(Confirm::Reload);
                } else {
                    self.reload();
                }
            }
            Action::Move => self.move_file(),
            Action::OpenWorkspace => {
                if self
                    .documents
                    .iter()
                    .any(|document| document.sheet.modified)
                {
                    self.confirm = Some(Confirm::OpenWorkspace);
                } else {
                    self.choose_workspace();
                }
            }
            Action::SaveWorkspace => self.save_workspace(false),
            Action::SaveWorkspaceAs => self.save_workspace(true),
            Action::ClearWorkspace => {
                if self
                    .documents
                    .iter()
                    .any(|document| document.sheet.modified)
                {
                    self.confirm = Some(Confirm::ClearWorkspace);
                } else {
                    self.clear_workspace();
                }
            }
            Action::QuickSave => self.quick_save(),
            Action::QuickOpen => self.quick_open(),
            Action::CopyWorkspace => self.copy_workspace(context),
            Action::PasteWorkspace => self.paste_workspace(context),
            Action::Exit => self.ask_exit(context),
            Action::Connect => {
                self.connect.open = true;
            }
            Action::Disconnect => {
                if self.session.pending_transaction {
                    self.confirm = Some(Confirm::Disconnect);
                } else {
                    self.submit(Task::Disconnect, "Disconnecting");
                }
            }
            Action::Ping => {
                self.submit(Task::Ping, "Testing connection");
            }
            Action::Commit => {
                self.submit(Task::Transaction(Transaction::Commit), "Committing");
            }
            Action::Rollback => {
                self.submit(Task::Transaction(Transaction::Rollback), "Rolling back");
            }
            Action::ReadOnly => {
                self.submit(
                    Task::ReadOnly(!self.session.read_only),
                    "Changing session mode",
                );
            }
            Action::OutputOn => {
                self.submit(
                    Task::DbmsOutput(!self.session.dbms_output),
                    "Changing DBMS Output",
                );
            }
            Action::Stats => {
                self.preferences.settings.session_statistics =
                    !self.preferences.settings.session_statistics;
                self.persist_preferences();
            }
            Action::Run | Action::Script | Action::Explain => self.execute_worksheet(action),
            Action::Cancel => {
                if let Some(worker) = &self.worker
                    && let Some(job) = &mut self.job
                {
                    worker.cancel();
                    job.label = "Cancellation requested";
                }
            }
            Action::Refresh => self.refresh_objects(),
            Action::Extract => self.extract_schema(),
            Action::RecycleBin => {
                self.show_results = true;
                self.submit(Task::RecycleBin, "Loading recycle bin");
            }
            Action::Find => {
                self.find.open = true;
            }
            Action::GoTo => {
                self.jump = Some(self.document().editor.line_column.0);
            }
            Action::FindFiles => {
                self.find.files_open = true;
            }
            Action::ShowSide(tab) => {
                self.show_browser = true;
                self.browser.tab = tab;
            }
            Action::ShowResults(tab) => {
                self.show_results = true;
                self.document_mut().results.tab = tab;
            }
            Action::Settings => {
                self.settings_open = true;
            }
            Action::About => {
                self.about_open = true;
            }
            Action::Format
            | Action::Comment
            | Action::Duplicate
            | Action::Upper
            | Action::Lower
            | Action::ToggleBookmark
            | Action::NextBookmark
            | Action::Complete => self.editor_action(action, context),
        }
    }

    fn extract_schema(&mut self) {
        let objects: Vec<ObjectRef> = self
            .browser
            .objects
            .iter()
            .filter(|object| {
                (self.browser.selected.is_empty() || self.browser.selected.contains(&object.name))
                    && !matches!(
                        object.kind.as_str(),
                        "CONSTRAINT" | "LOB" | "TABLE PARTITION" | "INDEX PARTITION"
                    )
            })
            .cloned()
            .collect();
        if objects.is_empty() {
            self.notice("Load and select objects from the Object List.");
        } else {
            self.submit(Task::Ddl(objects), "Extracting schema DDL");
        }
    }

    fn shortcuts(&mut self, context: &Context) {
        let modal = self.connect.open
            || self.find.open
            || self.find.files_open
            || self.confirm.is_some()
            || self.settings_open
            || self.about_open
            || self.jump.is_some()
            || self.cell_view.is_some();
        if modal {
            return;
        }
        let shortcuts = [
            (Modifiers::COMMAND, Key::N, Action::New),
            (Modifiers::COMMAND, Key::O, Action::Open),
            (Modifiers::COMMAND, Key::S, Action::Save),
            (
                Modifiers::COMMAND | Modifiers::SHIFT,
                Key::S,
                Action::SaveAs,
            ),
            (Modifiers::COMMAND, Key::W, Action::Close),
            (Modifiers::COMMAND, Key::F, Action::Find),
            (
                Modifiers::COMMAND | Modifiers::SHIFT,
                Key::F,
                Action::FindFiles,
            ),
            (Modifiers::COMMAND, Key::G, Action::GoTo),
            (Modifiers::COMMAND, Key::Slash, Action::Comment),
            (Modifiers::COMMAND, Key::D, Action::Duplicate),
            (Modifiers::COMMAND, Key::Space, Action::Complete),
            (Modifiers::CTRL, Key::Enter, Action::Run),
            (Modifiers::NONE, Key::F9, Action::Run),
            (Modifiers::NONE, Key::F5, Action::Script),
            (Modifiers::NONE, Key::F10, Action::Explain),
            (Modifiers::NONE, Key::Escape, Action::Cancel),
            (Modifiers::CTRL, Key::F2, Action::ToggleBookmark),
            (Modifiers::NONE, Key::F2, Action::NextBookmark),
            (
                Modifiers::ALT,
                Key::Num3,
                Action::ShowSide(SideTab::Objects),
            ),
            (
                Modifiers::ALT,
                Key::Num4,
                Action::ShowSide(SideTab::Outline),
            ),
        ];
        for (modifiers, key, action) in shortcuts {
            if context.input_mut(|input| input.consume_key(modifiers, key)) {
                self.action(action, context);
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, context: &Context, _: &mut eframe::Frame) {
        self.collect_events();
        if let Some(matches) = self
            .file_search
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            self.file_matches = matches;
            self.file_search = None;
            self.notice(format!("{} matching lines", self.file_matches.len()));
        }
        if self.dirty_snapshot && self.last_snapshot.elapsed() >= Duration::from_secs(15) {
            self.autosave();
        }
        if self.dirty_snapshot {
            context.request_repaint_after(Duration::from_secs(15));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        if context.input(|input| input.viewport().close_requested()) && !self.allow_exit {
            context.send_viewport_cmd(ViewportCommand::CancelClose);
            self.ask_exit(&context);
        }
        self.shortcuts(&context);
        self.receive_workspace_paste(&context);
        let dropped = context.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_owned())
                .collect::<Vec<_>>()
        });
        for path in dropped {
            self.open_file(path, None);
        }
        let title = format!("SQLTools — {}", self.document().name());
        context.send_viewport_cmd(ViewportCommand::Title(title));
        Panel::top("menu")
            .resizable(false)
            .frame(bar_frame(ui, 4, 1))
            .show(ui, |ui| self.menu(ui));
        Panel::top("toolbar")
            .resizable(false)
            .frame(bar_frame(ui, 6, 3))
            .show(ui, |ui| self.toolbar(ui));
        Panel::bottom("status")
            .resizable(false)
            .frame(bar_frame(ui, 7, 2))
            .show(ui, |ui| self.status(ui));
        if self.show_browser {
            Panel::left("browser")
                .default_size(260.0)
                .size_range(200.0..=470.0)
                .resizable(true)
                .frame(Frame::new().fill(ui.visuals().extreme_bg_color))
                .show(ui, |ui| self.side_panel(ui));
        }
        if self.show_results {
            let max = ui.available_height() * 0.65;
            Panel::bottom("results")
                .default_size(235.0)
                .size_range(100.0..=max.max(100.0))
                .resizable(true)
                .frame(Frame::new().fill(ui.visuals().extreme_bg_color))
                .show(ui, |ui| self.result_panel(ui));
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(ui.visuals().extreme_bg_color))
            .show(ui, |ui| self.editor_panel(ui));
        self.dialogs(&context);
    }
}

fn bar_frame(ui: &Ui, horizontal: i8, vertical: i8) -> Frame {
    Frame::new()
        .fill(ui.visuals().panel_fill)
        .inner_margin(egui::Margin::symmetric(horizontal, vertical))
}

fn accent(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(139, 187, 240)
    } else {
        Color32::from_rgb(33, 86, 151)
    }
}

fn apply_style(context: &Context, dark: bool) {
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    if !dark {
        use Color32 as C;
        visuals.panel_fill = C::from_rgb(237, 242, 247);
        visuals.window_fill = C::from_rgb(250, 252, 254);
        visuals.extreme_bg_color = C::from_rgb(253, 254, 255);
        visuals.faint_bg_color = C::from_rgb(243, 247, 252);
        visuals.override_text_color = Some(C::from_rgb(34, 48, 63));
        visuals.selection.bg_fill = C::from_rgb(181, 212, 251);
        visuals.selection.stroke.color = C::from_rgb(27, 76, 137);
        visuals.widgets.inactive.bg_fill = C::from_rgb(232, 239, 246);
        visuals.widgets.inactive.bg_stroke.color = C::from_rgb(186, 201, 217);
        visuals.widgets.hovered.bg_fill = C::from_rgb(219, 233, 250);
        visuals.widgets.active.bg_fill = C::from_rgb(205, 225, 250);
        visuals.window_stroke.color = C::from_rgb(170, 189, 209);
    }
    for state in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.noninteractive,
    ] {
        state.corner_radius = egui::CornerRadius::same(3);
    }
    let theme = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    context.set_theme(theme);
    context.set_visuals_of(theme, visuals);
    context.style_mut_of(theme, |style| {
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.interact_size.y = 20.0;
        style.spacing.button_padding = egui::vec2(7.0, 3.0);
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
    });
}

impl App {
    fn menu(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("New", Action::New),
                        ("Open…", Action::Open),
                        ("Reload", Action::Reload),
                        ("Save", Action::Save),
                        ("Save As…", Action::SaveAs),
                        ("Save All", Action::SaveAll),
                        ("Move / Rename…", Action::Move),
                        ("Close", Action::Close),
                    ],
                );
                ui.separator();
                ui.menu_button("Workspace", |ui| {
                    self.menu_entries(
                        ui,
                        &context,
                        &[
                            ("Open…", Action::OpenWorkspace),
                            ("Save", Action::SaveWorkspace),
                            ("Save As…", Action::SaveWorkspaceAs),
                            ("Close", Action::ClearWorkspace),
                        ],
                    )
                });
                ui.menu_button("Snapshot", |ui| {
                    self.menu_entries(
                        ui,
                        &context,
                        &[
                            ("Quick Save", Action::QuickSave),
                            ("Open Quick Save…", Action::QuickOpen),
                            ("Copy Workspace", Action::CopyWorkspace),
                            ("Paste Workspace", Action::PasteWorkspace),
                        ],
                    )
                });
                ui.menu_button("Recent Files", |ui| {
                    for path in self.preferences.recent.clone() {
                        if ui
                            .button(
                                path.file_name()
                                    .unwrap_or(path.as_os_str())
                                    .to_string_lossy(),
                            )
                            .on_hover_text(path.display().to_string())
                            .clicked()
                        {
                            self.open_file(path, None);
                            ui.close();
                        }
                    }
                });
                ui.separator();
                self.menu_entries(ui, &context, &[("Exit", Action::Exit)]);
            });
            ui.menu_button("Edit", |ui| self.edit_menu(ui, &context));
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.show_browser, "Side Panel");
                ui.checkbox(&mut self.show_results, "Results Panel");
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Object List", Action::ShowSide(SideTab::Objects)),
                        ("Object Viewer", Action::ShowSide(SideTab::Viewer)),
                        ("Code Outline", Action::ShowSide(SideTab::Outline)),
                        ("Files", Action::ShowSide(SideTab::Files)),
                        ("History", Action::ShowResults(ResultTab::History)),
                        ("Bind Variables", Action::ShowResults(ResultTab::Binds)),
                    ],
                );
            });
            ui.menu_button("Search", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Find / Replace…", Action::Find),
                        ("Go to Line…", Action::GoTo),
                        ("Find in Files…", Action::FindFiles),
                        ("Toggle Bookmark", Action::ToggleBookmark),
                        ("Next Bookmark", Action::NextBookmark),
                    ],
                )
            });
            ui.menu_button("Text", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Comment / Uncomment", Action::Comment),
                        ("Uppercase", Action::Upper),
                        ("Lowercase", Action::Lower),
                        ("Complete", Action::Complete),
                    ],
                )
            });
            ui.menu_button("Format", |ui| {
                self.menu_entries(ui, &context, &[("Format SQL", Action::Format)])
            });
            ui.menu_button("Grid", |ui| self.grid_menu(ui));
            ui.menu_button("Session", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Connect…", Action::Connect),
                        ("Disconnect", Action::Disconnect),
                        ("Test Connection", Action::Ping),
                        ("Commit", Action::Commit),
                        ("Rollback", Action::Rollback),
                        (
                            if self.session.read_only {
                                "Disable Read Only"
                            } else {
                                "Enable Read Only"
                            },
                            Action::ReadOnly,
                        ),
                        (
                            if self.session.dbms_output {
                                "Disable DBMS Output"
                            } else {
                                "Enable DBMS Output"
                            },
                            Action::OutputOn,
                        ),
                        (
                            if self.preferences.settings.session_statistics {
                                "Disable Statistics"
                            } else {
                                "Enable Statistics"
                            },
                            Action::Stats,
                        ),
                        ("Cancel", Action::Cancel),
                    ],
                )
            });
            ui.menu_button("Script", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Execute Statement      F9", Action::Run),
                        ("Run Script      F5", Action::Script),
                        ("Explain Plan      F10", Action::Explain),
                    ],
                )
            });
            ui.menu_button("Tools", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Refresh Objects", Action::Refresh),
                        ("Extract Schema DDL", Action::Extract),
                        ("Recycle Bin", Action::RecycleBin),
                        ("Settings…", Action::Settings),
                    ],
                )
            });
            ui.menu_button("Window", |ui| {
                let mut active = self.active;
                for (index, document) in self.documents.iter().enumerate() {
                    if ui
                        .selectable_value(&mut active, index, document.name())
                        .clicked()
                    {
                        ui.close();
                    }
                }
                self.active = active;
            });
            ui.menu_button("Help", |ui| {
                self.menu_entries(ui, &context, &[("About SQLTools", Action::About)])
            });
        });
    }

    fn menu_entries(&mut self, ui: &mut Ui, context: &Context, entries: &[(&str, Action)]) {
        for &(label, action) in entries {
            if ui
                .add_enabled(self.enabled(action), egui::Button::new(label))
                .clicked()
            {
                ui.close();
                self.action(action, context);
            }
        }
    }

    fn enabled(&self, action: Action) -> bool {
        match action {
            Action::Commit
            | Action::Rollback
            | Action::ReadOnly
            | Action::OutputOn
            | Action::Ping
            | Action::Disconnect
            | Action::Refresh
            | Action::Explain
            | Action::Extract
            | Action::RecycleBin => self.job.is_none() && self.session.connection.is_some(),
            Action::Run | Action::Script | Action::Connect => self.job.is_none(),
            Action::Cancel => self.job.is_some(),
            Action::Reload | Action::Move => self.document().sheet.path.is_some(),
            _ => true,
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        egui::ScrollArea::horizontal()
            .id_salt("toolbar-scroll")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (label, hint, action) in [
                        ("New", "New worksheet", Action::New),
                        ("Open…", "Open SQL or PL/SQL file", Action::Open),
                        ("Save", "Save worksheet", Action::Save),
                        ("|", "", Action::New),
                        ("Connect…", "Open an Oracle connection", Action::Connect),
                        (
                            "Commit",
                            "Commit current Oracle transaction",
                            Action::Commit,
                        ),
                        (
                            "Rollback",
                            "Roll back current Oracle transaction",
                            Action::Rollback,
                        ),
                        ("|", "", Action::New),
                        (
                            "▶ Execute",
                            "Execute selection or statement at caret (F9)",
                            Action::Run,
                        ),
                        (
                            "Run Script",
                            "Run selection or worksheet (F5)",
                            Action::Script,
                        ),
                        ("Explain", "Explain plan (F10)", Action::Explain),
                        (
                            "Cancel",
                            "Stop after the current Oracle call",
                            Action::Cancel,
                        ),
                        ("|", "", Action::New),
                        ("Format", "Format SQL", Action::Format),
                    ] {
                        if label == "|" {
                            ui.separator();
                        } else {
                            let label = if matches!(action, Action::Run) {
                                RichText::new(label).color(accent(ui)).strong()
                            } else {
                                RichText::new(label)
                            };
                            if ui
                                .add_enabled(self.enabled(action), egui::Button::new(label))
                                .on_hover_text(hint)
                                .clicked()
                            {
                                self.action(action, &context);
                            }
                        }
                    }
                });
            });
    }

    fn status(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let connected = self.session.connection.is_some();
            let color = if connected {
                Color32::from_rgb(34, 132, 90)
            } else {
                ui.visuals().weak_text_color()
            };
            ui.label(RichText::new("●").color(color).small());
            ui.label(
                self.session
                    .connection
                    .as_deref()
                    .unwrap_or("Not connected"),
            );
            if self.session.read_only {
                ui.label("Read only");
            }
            if self.session.pending_transaction {
                ui.label("Transaction pending");
            }
            ui.separator();
            if let Some(job) = &self.job {
                ui.spinner();
                ui.label(job.label);
            } else {
                ui.add(egui::Label::new(&self.output_status).truncate());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (line, column) = self.document().editor.line_column;
                ui.label(
                    RichText::new(format!("Ln {line}, Col {column}"))
                        .monospace()
                        .small(),
                );
                ui.separator();
                ui.label("Oracle");
            });
        });
    }
}
