mod diagram;
mod dialogs;
mod diff;
mod editor;
mod files;
mod keymap;
mod keymap_settings;
pub(crate) mod launcher;
mod object_administration;
mod open_files;
mod panels;
mod plan;
mod print_dialog;
mod source_control;
mod statistics;
mod theme;
mod workbook;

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
    oracle::{
        Bind, ConnectionReply, Credentials, Event, ObjectName, ObjectRef, ObjectResolution,
        SessionInfo, Task, Transaction, Worker,
    },
    script,
    workspace::{self, HistoryItem, LineEnding, OpenWorkspace, Preferences, Worksheet, Workspace},
};

use dialogs::{ConnectDialog, FindDialog};
use editor::{ClipboardRing, DisplayOption, Editor, EditorCommand, SplitLines};
use panels::{Browser, ResultTab, Results, SideTab};
use print_dialog::{PrintDialog, PrintMode, PrintTarget};
use theme::{Icons, NEW_FILE_ICON, OPEN_FOLDER_ICON, Toolbar, apply_style};
use workbook::{WindowLayout, WindowSwitch, Workbook};

pub(crate) use theme::window_icon;

const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(10);
const DEVELOPER_TOOLS_URL: &str = "https://dev.arhoch.com";

pub(super) struct Document {
    id: u64,
    sheet: Worksheet,
    editor: Editor,
    split_editor: Option<Editor>,
    results: Results,
}

impl Document {
    fn name(&self) -> &str {
        self.sheet.title()
    }
}

struct Job {
    document: u64,
    started: Instant,
    fetching: Option<usize>,
    label: &'static str,
    export_progress: Option<(usize, usize)>,
    step_to: Option<usize>,
    object: Option<ObjectContinuation>,
    lob_action: Option<panels::LobAction>,
}

enum ObjectContinuation {
    Resolve {
        command: Action,
        name: ObjectName,
        result: Option<ObjectResolution>,
    },
    Columns(ObjectName),
    PrepareAdministration(Option<object_administration::AdministrationReview>),
    RefreshAfterAdministration,
}

struct SubstitutionPrompt {
    variable: String,
    line: usize,
    value: String,
    focus: bool,
}

#[derive(Clone, Copy)]
enum Confirm {
    Close(usize),
    CloseWorksheets(Option<u64>),
    Exit,
    Disconnect,
    AbandonConnection,
    RecoverConnection,
    ReplaceConnection,
    OpenWorkspace,
    OpenWorkspaceFile,
    ClearWorkspace,
    Reload,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    New,
    Open,
    OpenUnderCursor,
    RevealFile,
    LocateWorksheet,
    CopyFileLocation,
    FileSettings,
    OpenSettingsFolder,
    SourceControl(source_control::Repository, source_control::Operation),
    Save,
    SaveAs,
    SaveAll,
    Print(PrintTarget, PrintMode),
    SetLineEnding(LineEnding),
    Close,
    CloseOthers,
    CloseAll,
    ArrangeWindows(WindowLayout),
    ArrangeIcons,
    SwitchWindow(WindowSwitch),
    Reload,
    Move,
    OpenWorkspace,
    SaveWorkspace,
    SaveWorkspaceAs,
    ClearWorkspace,
    QuickSave,
    QuickOpen,
    OpenAutosaved,
    CopyWorkspace,
    PasteWorkspace,
    Exit,
    Connect,
    Reconnect,
    Disconnect,
    Ping,
    Commit,
    Rollback,
    ReadOnly,
    OutputOn,
    Stats,
    ConfigureStats,
    HaltOnError,
    ToggleSubstitution,
    Run,
    RunFrom,
    RunStep,
    Script,
    Explain,
    Cancel,
    AbandonConnection,
    Refresh,
    Extract,
    SchemaDiagram,
    ExtractSettings,
    TransformTable,
    RecycleBin,
    Format,
    FormatSettings,
    Editor(EditorCommand),
    ToggleDisplay(DisplayOption),
    Comment,
    Duplicate,
    Upper,
    Lower,
    ToggleBookmark,
    NextBookmark,
    PreviousBookmark,
    ClearBookmarks,
    Find,
    FindNext,
    FindPrevious,
    FindSelected(bool),
    NextError,
    PreviousError,
    QuickQuery,
    QuickCount,
    FindObject,
    LoadDdl,
    Cut,
    Copy,
    Paste,
    PasteRing,
    CopyBookmarks,
    CutBookmarks,
    DeleteBookmarks,
    SetNumberedBookmark(usize),
    GoToNumberedBookmark(usize),
    CycleResultTab(bool),
    CycleFocus(bool),
    Diff,
    Undo,
    Redo,
    GoTo,
    FindFiles,
    Complete,
    Autocomplete,
    ShowSide(SideTab),
    ShowResults(ResultTab),
    Settings,
    Launcher,
    About,
    Help,
}

#[derive(Clone, Copy)]
enum KeyPrefix {
    Session,
    Editor,
    Format,
    Files,
    Workspace,
}

pub(super) struct App {
    pub(super) preferences: Preferences,
    storage: Option<PathBuf>,
    recovery_file: Option<OpenWorkspace>,
    pub(super) documents: Vec<Document>,
    active: usize,
    workbook: Workbook,
    next_id: u64,
    workspace_file: Option<OpenWorkspace>,
    pending_workspace: Option<PathBuf>,
    dirty_snapshot: bool,
    last_snapshot: Instant,
    window_document_name: String,
    output_status: String,
    worker: Option<Worker>,
    job: Option<Job>,
    grid_transfer: Option<panels::GridTransferJob>,
    viewer_directory: Option<tempfile::TempDir>,
    grid_settings_open: bool,
    grid_dialog: panels::GridDialog,
    export_number: usize,
    pub(super) session: SessionInfo,
    connect: ConnectDialog,
    script_connect_line: Option<usize>,
    pending_credentials: Option<Credentials>,
    confirm: Option<Confirm>,
    allow_exit: bool,
    browser: Browser,
    show_browser: bool,
    show_results: bool,
    browser_rect: Option<egui::Rect>,
    viewer_rect: Option<egui::Rect>,
    results_rect: Option<egui::Rect>,
    settings_open: bool,
    file_settings_open: bool,
    format_options: Option<script::FormatOptions>,
    extraction_options: Option<crate::oracle::DdlOptions>,
    print_dialog: Option<PrintDialog>,
    worksheet_diff: Option<diff::DiffDialog>,
    statistics_dialog: Option<statistics::StatisticsDialog>,
    diagram: diagram::Diagram,
    launcher: Option<launcher::Launcher>,
    administration_review: Option<object_administration::AdministrationReview>,
    source_control_job: Option<source_control::Pending>,
    clipboard: ClipboardRing,
    split_lines: Option<SplitLines>,
    about_open: bool,
    help_open: bool,
    find: FindDialog,
    jump: Option<usize>,
    pub(super) binds: Vec<(String, Bind)>,
    pub(super) file_search: Option<Receiver<Vec<(PathBuf, usize, String)>>>,
    pub(super) file_matches: Vec<(PathBuf, usize, String)>,
    pub(super) cell_view: Option<(String, String)>,
    paste_pending: bool,
    icons: Icons,
    key_prefix: Option<(KeyPrefix, Instant)>,
    keymap: Option<keymap::Keymap>,
    keymap_chord: keymap::ChordState,
    dialog_return_focus: Option<egui::Id>,
    substitution: Option<SubstitutionPrompt>,
}

impl App {
    pub fn new(context: &eframe::CreationContext<'_>, paths: Vec<PathBuf>) -> Self {
        Self::initialize(&context.egui_ctx, workspace::config_directory(), paths)
    }

    fn initialize(context: &Context, storage: Option<PathBuf>, paths: Vec<PathBuf>) -> Self {
        let preferences = storage
            .as_ref()
            .and_then(|path| fs::read(path.join("preferences.json")).ok())
            .and_then(|bytes| serde_json::from_slice::<Preferences>(&bytes).ok())
            .unwrap_or_default();
        let keymap = preferences
            .settings
            .keymap_text
            .as_deref()
            .and_then(|source| {
                keymap_settings::load_keymap(source)
                    .ok()
                    .map(|(map, _)| map)
            });
        theme::load_fonts(context);
        apply_style(context, preferences.settings.dark_mode);
        let wake = context.clone();
        let worker = Worker::start(move || wake.request_repaint());
        let (worker, status) = match worker {
            Ok(worker) => (Some(worker), "Ready".into()),
            Err(error) => (None, format!("Oracle worker could not start: {error}")),
        };
        let mut app = Self {
            preferences,
            storage,
            recovery_file: None,
            documents: Vec::new(),
            active: 0,
            workbook: Workbook::default(),
            next_id: 1,
            workspace_file: None,
            pending_workspace: None,
            dirty_snapshot: false,
            last_snapshot: Instant::now(),
            window_document_name: String::new(),
            output_status: status,
            worker,
            job: None,
            grid_transfer: None,
            viewer_directory: None,
            grid_settings_open: false,
            grid_dialog: Default::default(),
            export_number: 1,
            session: SessionInfo::default(),
            connect: ConnectDialog::default(),
            script_connect_line: None,
            pending_credentials: None,
            confirm: None,
            allow_exit: false,
            browser: Browser::default(),
            show_browser: true,
            show_results: true,
            browser_rect: None,
            viewer_rect: None,
            results_rect: None,
            settings_open: false,
            file_settings_open: false,
            format_options: None,
            extraction_options: None,
            print_dialog: None,
            worksheet_diff: None,
            statistics_dialog: None,
            diagram: diagram::Diagram::default(),
            launcher: None,
            administration_review: None,
            source_control_job: None,
            clipboard: ClipboardRing::default(),
            split_lines: None,
            about_open: false,
            help_open: false,
            find: FindDialog::default(),
            jump: None,
            binds: Vec::new(),
            file_search: None,
            file_matches: Vec::new(),
            cell_view: None,
            paste_pending: false,
            icons: Icons::new(context),
            key_prefix: None,
            keymap,
            keymap_chord: keymap::ChordState::default(),
            dialog_return_focus: None,
            substitution: None,
        };
        if app.preferences.settings.autosave {
            app.acquire_recovery_file();
        }
        if paths.is_empty()
            && let Some(path) = app.recovery_file.as_ref().map(|file| file.path())
            && let Ok(workspace) = Workspace::load(path)
        {
            app.restore(workspace);
            app.output_status = "Workspace restored".into();
        }
        for path in paths {
            if crate::legacy::workspace_extension(&path) {
                app.open_workspace(path);
            } else {
                app.open_file(path, None);
            }
        }
        if app.documents.is_empty() {
            app.new_document(String::new(), None);
        }
        if app.preferences.settings.classic_layout {
            app.present_side_tab(SideTab::Files);
        }
        app
    }

    fn document(&self) -> &Document {
        &self.documents[self.active]
    }
    fn document_mut(&mut self) -> &mut Document {
        &mut self.documents[self.active]
    }

    fn activate_document(&mut self, index: usize) {
        self.workbook.restore(self.documents[index].id);
        if self.active != index {
            self.workbook.previous = self.documents.get(self.active).map(|doc| doc.id);
            self.active = index;
            self.dirty_snapshot = true;
        }
    }

    pub(super) fn new_document(&mut self, text: String, title: Option<String>) {
        self.add_document(Worksheet::new(text), title);
    }

    pub(super) fn add_document(&mut self, mut sheet: Worksheet, title: Option<String>) {
        let id = self.next_id;
        self.next_id += 1;
        if title.is_some() {
            sheet.label = title;
        }
        let mut editor = Editor::default();
        editor.goto = sheet.caret_line;
        if let (Some(line), Some(column)) = (sheet.caret_line, sheet.caret_column) {
            let offset = workspace::position_offset(&sheet.text, line, column);
            editor.select_bytes(&sheet.text, offset..offset);
        }
        self.documents.push(Document {
            id,
            sheet,
            editor,
            split_editor: None,
            results: Results::default(),
        });
        self.activate_document(self.documents.len() - 1);
        self.dirty_snapshot = true;
    }

    fn submit(&mut self, task: Task, label: &'static str) -> bool {
        self.submit_for_document(task, label, self.document().id)
    }

    fn submit_for_document(&mut self, task: Task, label: &'static str, id: u64) -> bool {
        if self.job.is_some() {
            self.output_status = "Oracle is busy.".into();
            return false;
        }
        if self.worker.as_ref().is_some_and(|worker| {
            let grid = &self.preferences.settings.grid;
            worker.submit_with_options(
                task,
                id,
                grid.lob,
                grid.history.enabled && !grid.history.valid_only,
            )
        }) {
            self.job = Some(Job {
                document: id,
                started: Instant::now(),
                fetching: None,
                label,
                step_to: None,
                object: None,
                lob_action: None,
                export_progress: None,
            });
            true
        } else {
            self.output_status = "Oracle worker is unavailable.".into();
            false
        }
    }

    fn connect_to(&mut self, credentials: Credentials) {
        let settings = &self.preferences.settings;
        if let Some(line) = self.script_connect_line.take() {
            if self.worker.as_ref().is_some_and(|worker| {
                worker.provide_connection(
                    credentials,
                    settings.timeout_seconds,
                    settings.connect_timeout_seconds,
                    settings.use_dbms_output,
                )
            }) {
                self.connect.clear();
                if let Some(job) = &mut self.job {
                    job.label = "Connecting";
                }
            } else {
                self.connect.clear();
                self.notice(format!(
                    "The connection prompt at line {line} is no longer active."
                ));
            }
            return;
        }
        let tag = credentials.profile.name.clone();
        if self.submit(
            Task::Connect {
                credentials,
                timeout: settings.timeout_seconds,
                connect_timeout: settings.connect_timeout_seconds,
                dbms_output: settings.use_dbms_output,
            },
            "Connecting",
        ) {
            self.connection_started(tag);
        }
    }

    fn abandon_connection(&mut self, context: &Context) {
        let Some(worker) = &mut self.worker else {
            return;
        };
        let wake = context.clone();
        if let Err(error) = worker.abandon(move || wake.request_repaint()) {
            self.notice(format!("Could not abandon the Oracle connection. {error}"));
            return;
        }
        self.job = None;
        self.substitution = None;
        if self.script_connect_line.take().is_some() {
            self.connect.clear();
        }
        self.session = SessionInfo::default();
        self.connect.forget_session_profile();
        self.binds.clear();
        self.browser.clear_connection();
        self.diagram.close();
        for document in &mut self.documents {
            document.results.retain_cursors(&[]);
        }
        self.notice("Oracle connection abandoned. The previous session is closing.");
    }

    fn recover_connection(&mut self, context: &Context) {
        let document = self.document().id;
        let Some(worker) = &mut self.worker else {
            return;
        };
        let wake = context.clone();
        let settings = &self.preferences.settings;
        let updated = self
            .pending_credentials
            .take()
            .map(|credentials| ConnectionReply {
                credentials,
                timeout: settings.timeout_seconds,
                connect_timeout: settings.connect_timeout_seconds,
                dbms_output: settings.use_dbms_output,
            });
        let tag = updated
            .as_ref()
            .map(|login| login.credentials.profile.name.clone());
        if let Err(error) = worker.reconnect_busy(
            document,
            updated,
            self.binds.clone(),
            self.session.substitution,
            move || wake.request_repaint(),
        ) {
            self.notice(format!("Could not start a new Oracle session. {error}"));
            return;
        }
        self.substitution = None;
        if self.script_connect_line.take().is_some() {
            self.connect.clear();
        }
        if let Some(tag) = tag {
            self.connection_started(tag);
        } else {
            self.connection_failed();
        }
        self.session = SessionInfo {
            can_reconnect: true,
            ..SessionInfo::default()
        };
        self.browser.clear_connection();
        for document in &mut self.documents {
            document.results.retain_cursors(&[]);
        }
        self.job = Some(Job {
            document,
            started: Instant::now(),
            fetching: None,
            label: "Reconnecting",
            step_to: None,
            object: None,
            lob_action: None,
            export_progress: None,
        });
        self.notice("Opening a new Oracle session. Verify the outcome of any previous call.");
    }

    fn collect_events(&mut self, context: &Context) {
        while let Some((id, event)) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.events.try_recv().ok())
        {
            let document = self.documents.iter().position(|document| document.id == id);
            match event {
                Event::ConnectionPrompt { line } => {
                    self.script_connect_line = Some(line);
                    self.open_connection_dialog();
                    self.notice(format!(
                        "CONNECT at line {line} is waiting for a connection."
                    ));
                    if let Some(job) = &mut self.job {
                        job.label = "Waiting for Oracle connection";
                    }
                }
                Event::Substitution { variable, line } => {
                    self.substitution = Some(SubstitutionPrompt {
                        variable,
                        line,
                        value: String::new(),
                        focus: true,
                    });
                    if let Some(job) = &mut self.job {
                        job.label = "Waiting for a substitution variable";
                    }
                }
                Event::RestoringConnection => {
                    self.notice("Restoring Oracle connection before executing.")
                }
                Event::Status(status) => {
                    if self.session.can_reconnect && !status.can_reconnect {
                        self.connect.forget_session_profile();
                    }
                    if status.connection.is_none() || status.generation != self.session.generation {
                        self.diagram.close();
                    }
                    if status.connection.is_none()
                        || status.generation != self.session.generation
                        || status.schema != self.session.schema
                    {
                        self.browser.clear_connection();
                        self.browser.schema.clone_from(&status.schema);
                    }
                    for document in &mut self.documents {
                        document.results.retain_cursors(&status.cursors);
                    }
                    self.session = status;
                }
                Event::ExportProgress { written, total } => {
                    if let Some(job) = &mut self.job {
                        job.export_progress = Some((written, total));
                    }
                }
                Event::ExportSaved(path) => self.notice(format!("Saved {}", path.display())),
                Event::ExportReadyToOpen(path) => self.open_grid_export(path),
                Event::Grid(grid) => {
                    if let Some(index) = document {
                        let fetch = self
                            .job
                            .as_mut()
                            .filter(|job| job.document == id)
                            .and_then(|job| job.fetching.take());
                        self.documents[index].results.add_grid(grid, fetch, None);
                    }
                }
                Event::QueryResult {
                    grid,
                    query,
                    filling,
                } => {
                    if let Some(index) = document {
                        let elapsed = self
                            .job
                            .as_ref()
                            .filter(|job| job.document == id)
                            .map(|job| job.started.elapsed());
                        self.documents[index]
                            .results
                            .start_query(grid, query, filling, elapsed);
                        if filling && index == self.active && self.show_results {
                            // Paint the first batch before draining the rest of the page.
                            context.request_repaint();
                            break;
                        }
                    }
                }
                Event::QueryPage { cursor, grid } => {
                    if let Some(index) = document {
                        let elapsed = self
                            .job
                            .as_ref()
                            .filter(|job| job.document == id)
                            .map(|job| job.started.elapsed());
                        self.documents[index]
                            .results
                            .finish_query_page(cursor, grid, elapsed);
                    }
                }
                Event::LobPreviews(values) => {
                    self.apply_lob_previews(document, values);
                }
                Event::Plan(plan) => {
                    if let Some(index) = document {
                        let results = &mut self.documents[index].results;
                        results.plan = Some(plan);
                        results.plan_tree = None;
                        results.auto_tab(ResultTab::Plan);
                    }
                }
                Event::PlanTree { nodes, truncated } => {
                    if let Some(index) = document {
                        self.documents[index].results.plan_tree =
                            Some(plan::PlanTree::new(nodes, truncated));
                    }
                }
                Event::Statistics(grid) => {
                    if let Some(index) = document {
                        self.documents[index].results.statistics.set_sample(grid);
                    }
                }
                Event::Output(message) => {
                    if self.job.as_ref().is_some_and(|job| {
                        matches!(
                            job.label,
                            "Testing connection" | "Connecting" | "Reconnecting"
                        )
                    }) {
                        self.output_status = message.clone();
                    }
                    if let Some(index) = document {
                        self.documents[index].results.push_output(None, message);
                    }
                }
                Event::Error { line, message } => {
                    if self.connect.connecting {
                        self.connection_failed();
                    }
                    if let Some(job) = &mut self.job {
                        job.step_to = None;
                        if job.lob_action.take().is_some()
                            && let Some(index) = document
                        {
                            self.documents[index].results.lob_values_loaded();
                        }
                        if !matches!(
                            job.object,
                            Some(ObjectContinuation::RefreshAfterAdministration)
                        ) {
                            job.object = None;
                        }
                    }
                    self.output_status = message.clone();
                    if let Some(index) = document {
                        let results = &mut self.documents[index].results;
                        results.push_output(line, message);
                        results.auto_tab(ResultTab::Output);
                    }
                    self.show_results = true;
                }
                Event::History { sql, summary } => {
                    self.output_status = summary.clone();
                    let settings = &self.preferences.settings.grid.history;
                    let history = if settings.global {
                        &mut self.preferences.history
                    } else if let Some(index) = document {
                        &mut self.documents[index].results.history
                    } else {
                        continue;
                    };
                    settings.push(
                        history,
                        HistoryItem {
                            time: time::OffsetDateTime::now_local()
                                .unwrap()
                                .format(&time::macros::format_description!(
                                    "[year]-[month]-[day] [hour]:[minute]:[second]"
                                ))
                                .unwrap(),
                            sql,
                            summary,
                        },
                    );
                    self.dirty_snapshot = true;
                }
                Event::Bindings(binds) => self.binds = binds,
                Event::Objects(objects) => {
                    self.browser.replace_objects(objects);
                }
                Event::Schemas(schemas) => self.browser.schemas = schemas,
                Event::ResolvedObject { name, resolution } => {
                    if let Some(job) = self.job.as_mut().filter(|job| job.document == id)
                        && let Some(ObjectContinuation::Resolve {
                            name: expected,
                            result,
                            ..
                        }) = &mut job.object
                        && *expected == name
                    {
                        *result = resolution;
                    }
                }
                Event::ObjectColumns { columns, .. } => {
                    if let Some(job) = self.job.as_ref().filter(|job| job.document == id)
                        && let Some(ObjectContinuation::Columns(name)) = &job.object
                        && let Some(index) = document
                    {
                        panels::set_column_choices(&mut self.documents[index], name, &columns);
                    }
                }
                Event::Object(details) => {
                    self.browser.set_details(details);
                    self.present_side_tab(self.browser.description_destination);
                }
                Event::Ddl { title, text } => {
                    if let Some(job) = self.job.as_mut().filter(|job| job.document == id)
                        && let Some(ObjectContinuation::PrepareAdministration(review)) =
                            &mut job.object
                    {
                        *review = Some(object_administration::AdministrationReview::new(
                            job.label, title, text,
                        ));
                    } else {
                        self.new_document(text, Some(title));
                    }
                }
                Event::Finished => {
                    self.substitution = None;
                    if self.script_connect_line.take().is_some() {
                        self.connect.clear();
                    }
                    if self.connect.connecting {
                        self.connection_succeeded(context);
                    }
                    if let Some(job) = self.job.take() {
                        if let Some(index) = document {
                            self.documents[index].results.interrupt_query_page();
                        }
                        if let Some(action) = job.lob_action {
                            self.finish_lob_action(context, document, action);
                        }
                        if let Some(line) = job.step_to
                            && let Some(index) = document
                        {
                            self.documents[index].editor.goto = Some(line);
                        }
                        match job.object {
                            Some(ObjectContinuation::Resolve {
                                command,
                                name,
                                result,
                            }) => {
                                if let Some(index) = document {
                                    self.use_resolved_object(index, command, name, result);
                                }
                            }
                            Some(ObjectContinuation::PrepareAdministration(review)) => {
                                self.administration_review = review;
                            }
                            Some(ObjectContinuation::RefreshAfterAdministration) => {
                                self.refresh_objects();
                            }
                            _ => {}
                        }
                    }
                }
            }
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
        let started = Instant::now();
        let document = self.document();
        let text = &document.sheet.text;
        let selection = document.editor.selection.clone();
        let selected = if selection.is_empty() {
            0..0
        } else {
            script::char_to_byte(text, selection.start)..script::char_to_byte(text, selection.end)
        };
        let column_selection = document.editor.column_selection_text(text);
        let mut step_to = None;
        let statement_at_cursor = || {
            let offset = script::char_to_byte(text, document.editor.caret);
            if matches!(action, Action::RunStep) {
                script::step_at_cursor(text, offset)
            } else {
                script::at_cursor(text, offset).map(|statement| (statement, None))
            }
        };
        let (source, start_line) = if let Some(source) = column_selection.as_deref() {
            (source, document.editor.column_selection_line().unwrap_or(1))
        } else if !selected.is_empty() {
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
        } else if let Some((statement, next_line)) = statement_at_cursor() {
            if matches!(action, Action::RunFrom) {
                (&text[statement.bytes.start..], statement.line)
            } else {
                step_to = next_line;
                (statement.text(text), statement.line)
            }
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
                halt_on_error: self.preferences.settings.halt_on_error,
                progressive: true,
                idle_probe_timeout_ms: self.preferences.settings.idle_probe_timeout_ms,
            }
        };
        let label = if matches!(action, Action::Explain) {
            "Getting plan"
        } else {
            "Executing"
        };
        if self.submit(task, label) {
            if let Some(job) = &mut self.job {
                job.step_to = step_to;
                job.started = started;
            }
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
        if !matches!(action, Action::PasteRing) {
            self.clipboard.end_paste();
        }
        match action {
            Action::New => self.new_document(String::new(), None),
            Action::Open => self.choose_open(),
            Action::OpenUnderCursor => self.open_under_cursor(),
            Action::RevealFile => self.reveal_file(),
            Action::LocateWorksheet => self.locate_worksheet(context),
            Action::CopyFileLocation => {
                if let Some(path) = &self.document().sheet.path {
                    context.copy_text(path.display().to_string());
                }
            }
            Action::FileSettings => self.file_settings_open = true,
            Action::OpenSettingsFolder => self.open_settings_folder(),
            Action::SourceControl(repo, operation) => {
                if let Some(path) = self.document().sheet.path.as_deref()
                    && let Some(request) = source_control::Request::for_path(
                        &self.preferences.settings,
                        path,
                        repo,
                        operation,
                    )
                {
                    self.run_source_control(context, request);
                }
            }
            Action::Save => {
                self.save_file(self.active, false);
            }
            Action::SaveAs => {
                self.save_file(self.active, true);
            }
            Action::SaveAll => {
                self.save_all();
            }
            Action::Print(target, mode) => self.open_print_dialog(context, target, mode),
            Action::Diff => self.open_diff(),
            Action::ToggleDisplay(option) => {
                let setting = option.setting(&mut self.preferences.settings);
                *setting = !*setting;
                self.persist_preferences();
            }
            Action::PasteRing => self.paste_from_ring(context),
            Action::CopyBookmarks | Action::CutBookmarks | Action::DeleteBookmarks => {
                self.bookmarked_lines(
                    context,
                    !matches!(action, Action::DeleteBookmarks),
                    !matches!(action, Action::CopyBookmarks),
                );
            }
            Action::SetNumberedBookmark(index) => {
                let document = self.document_mut();
                let line = document.editor.line_column.0;
                let slot = &mut document.sheet.numbered_bookmarks[index];
                *slot = (*slot != Some(line)).then_some(line);
                self.dirty_snapshot = true;
            }
            Action::GoToNumberedBookmark(index) => {
                if let Some(line) = self.document().sheet.numbered_bookmarks[index] {
                    self.document_mut().editor.goto = Some(line);
                }
            }
            Action::CycleResultTab(forward) => {
                self.show_results = true;
                self.document_mut().results.cycle_tab(forward);
            }
            Action::CycleFocus(forward) => self.cycle_focus(context, forward),
            Action::SetLineEnding(ending) => {
                let sheet = &mut self.document_mut().sheet;
                if sheet.line_ending != ending {
                    sheet.line_ending = ending;
                    sheet.modified = true;
                    self.dirty_snapshot = true;
                }
            }
            Action::Close => self.ask_close(self.active),
            Action::CloseOthers => self.ask_close_worksheets(Some(self.document().id)),
            Action::CloseAll => self.ask_close_worksheets(None),
            Action::ArrangeWindows(layout) => self.workbook.layout = layout,
            Action::ArrangeIcons => self.workbook.arrange_icons(&self.documents),
            Action::SwitchWindow(direction) => self.switch_window(direction, context),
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
            Action::OpenAutosaved => self.open_autosaved(),
            Action::CopyWorkspace => self.copy_workspace(context),
            Action::PasteWorkspace => self.paste_workspace(context),
            Action::Exit => self.ask_exit(context),
            Action::Connect => {
                self.open_connection_dialog();
            }
            Action::Reconnect => {
                if self.reconnect_updated_profile(context) {
                    return;
                }
                if self.session.can_reconnect
                    && (self.job.is_some() || self.session.pending_transaction)
                {
                    self.confirm = Some(Confirm::RecoverConnection);
                } else if self.session.can_reconnect {
                    self.submit(Task::Reconnect, "Reconnecting");
                } else {
                    self.open_connection_dialog();
                }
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
            Action::ConfigureStats => self.open_statistics_settings(),
            Action::HaltOnError => {
                self.preferences.settings.halt_on_error = !self.preferences.settings.halt_on_error;
                self.persist_preferences();
            }
            Action::ToggleSubstitution => {
                self.submit(
                    Task::SetSubstitution(!self.session.substitution),
                    "Updating substitution settings",
                );
            }
            Action::Editor(command) => self.editor_command(command, context),
            Action::Run | Action::RunFrom | Action::RunStep | Action::Script | Action::Explain => {
                self.execute_worksheet(action)
            }
            Action::Cancel => {
                if let Some(worker) = &self.worker
                    && let Some(job) = &mut self.job
                {
                    worker.cancel();
                    job.label = "Cancellation requested";
                }
            }
            Action::AbandonConnection => {
                if self.job.is_some() || self.session.connection.is_some() {
                    self.confirm = Some(Confirm::AbandonConnection);
                }
            }
            Action::Refresh => self.refresh_objects(),
            Action::Extract => self.extract_schema(),
            Action::SchemaDiagram => self.open_schema_diagram(context),
            Action::ExtractSettings => {
                self.extraction_options = Some(self.preferences.settings.extraction)
            }
            Action::TransformTable => self.transform_selected_table(),
            Action::RecycleBin => {
                self.show_results = true;
                self.submit(Task::RecycleBin, "Loading recycle bin");
            }
            Action::Find => {
                self.find.open = true;
            }
            Action::FindNext => self.search_editor(0),
            Action::FindPrevious => self.search_editor(3),
            Action::FindSelected(forward) => self.find_selection(forward),
            Action::NextError | Action::PreviousError => {
                self.jump_to_error(matches!(action, Action::NextError))
            }
            Action::QuickQuery | Action::QuickCount | Action::FindObject | Action::LoadDdl => {
                self.object_at_cursor(action, context)
            }
            Action::GoTo => {
                self.jump = Some(self.document().editor.line_column.0);
            }
            Action::FindFiles => {
                self.find.files_open = true;
            }
            Action::ShowSide(tab) => self.open_side_tab(tab, context),
            Action::ShowResults(tab) => {
                self.show_results = true;
                self.document_mut().results.tab = tab;
            }
            Action::Settings => {
                self.settings_open = true;
            }
            Action::Launcher => {
                self.launcher = Some(launcher::Launcher::open(None, Vec::new()));
            }
            Action::About => {
                self.about_open = true;
            }
            Action::Help => {
                self.help_open = true;
            }
            Action::FormatSettings => {
                self.format_options = Some(self.preferences.settings.formatting)
            }
            Action::Format if context.input(|input| input.modifiers.shift) => {
                self.format_options = Some(self.preferences.settings.formatting);
            }
            Action::Format
            | Action::Comment
            | Action::Duplicate
            | Action::Upper
            | Action::Lower
            | Action::ToggleBookmark
            | Action::NextBookmark
            | Action::PreviousBookmark
            | Action::ClearBookmarks
            | Action::Cut
            | Action::Copy
            | Action::Paste
            | Action::Undo
            | Action::Redo
            | Action::Complete
            | Action::Autocomplete => self.editor_action(action, context),
        }
    }

    fn extract_schema(&mut self) {
        let objects: Vec<ObjectRef> = self
            .browser
            .objects
            .iter()
            .enumerate()
            .filter(|(index, object)| {
                (self.browser.selected.is_empty() || self.browser.selected.contains(index))
                    && !matches!(
                        object.kind.as_str(),
                        "CONSTRAINT" | "LOB" | "TABLE PARTITION" | "INDEX PARTITION"
                    )
            })
            .map(|(_, object)| object.clone())
            .collect();
        if objects.is_empty() {
            self.notice("Load and select objects from the Object List.");
        } else {
            let options = self.preferences.settings.extraction;
            self.submit(
                Task::DdlWithOptions { objects, options },
                "Extracting schema DDL",
            );
        }
    }

    fn open_schema_diagram(&mut self, context: &Context) {
        let Some(worker) = &self.worker else {
            return;
        };
        let schema = if self.browser.schema.trim().is_empty() {
            self.session.schema.as_str()
        } else {
            self.browser.schema.trim()
        };
        let selected = self
            .browser
            .selected
            .iter()
            .filter_map(|&index| self.browser.objects.get(index))
            .filter(|object| object.owner == schema && object.kind == "TABLE")
            .map(|object| object.name.clone())
            .collect();
        self.diagram.open(worker, schema.into(), selected, context);
    }

    fn dialog_open(&self) -> bool {
        self.connect.open
            || self.find.open
            || self.find.files_open
            || self.confirm.is_some()
            || self.settings_open
            || self.grid_settings_open
            || self.file_settings_open
            || self.format_options.is_some()
            || self.extraction_options.is_some()
            || self.print_dialog.is_some()
            || self.worksheet_diff.is_some()
            || self.statistics_dialog.is_some()
            || self.launcher.is_some()
            || self.administration_review.is_some()
            || self.split_lines.is_some()
            || self.about_open
            || self.help_open
            || self.jump.is_some()
            || self.cell_view.is_some()
            || self.substitution.is_some()
            || self.document().results.output_dialog_open()
            || self.document().editor.column_dialog_open()
    }

    fn shortcuts(&mut self, context: &Context) {
        if self.dialog_open() {
            self.key_prefix = None;
            self.keymap_chord.clear();
            return;
        }
        if self.document().editor_focused(context)
            && context.input_mut(|input| {
                editor::consume_exact_key(input, Modifiers::COMMAND | Modifiers::SHIFT, Key::V)
            })
        {
            self.action(Action::PasteRing, context);
            return;
        }
        self.clipboard.observe_input(context);
        if self.handle_grid_find(context) || self.grid_copy_as_shortcut(context) {
            return;
        }
        if self.custom_shortcuts(context) {
            return;
        }
        if self.keyboard_chord(context) {
            return;
        }
        for (optional, mode) in [
            (Modifiers::SHIFT, PrintMode::Preview),
            (Modifiers::NONE, PrintMode::Print),
        ] {
            if !context.input_mut(|input| {
                editor::consume_exact_key(input, Modifiers::COMMAND | optional, Key::P)
                    || editor::consume_exact_key(input, Modifiers::CTRL | optional, Key::P)
            }) {
                continue;
            }
            let target = if self.show_results && self.document().results.has_grid_focus(context) {
                PrintTarget::Grid
            } else {
                PrintTarget::Worksheet
            };
            self.action(Action::Print(target, mode), context);
            return;
        }
        #[cfg(target_os = "macos")]
        if context.input_mut(|input| editor::consume_exact_key(input, Modifiers::MAC_CMD, Key::W)) {
            self.action(Action::Close, context);
            return;
        }
        for (modifiers, key, action) in direct_shortcuts() {
            if context.input_mut(|input| editor::consume_exact_key(input, modifiers, key)) {
                self.action(action, context);
            }
        }
        for (index, key) in [
            Key::Num0,
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ]
        .into_iter()
        .enumerate()
        {
            if context.input_mut(|input| {
                editor::consume_exact_key(input, Modifiers::CTRL | Modifiers::SHIFT, key)
            }) {
                self.action(Action::SetNumberedBookmark(index), context);
            } else if context
                .input_mut(|input| editor::consume_exact_key(input, Modifiers::CTRL, key))
            {
                self.action(Action::GoToNumberedBookmark(index), context);
            }
        }
    }
}

impl App {
    fn cycle_focus(&self, context: &Context, forward: bool) {
        let areas = [
            (
                self.show_browser.then_some(self.browser_rect).flatten(),
                self.browser.tab_focus,
            ),
            (
                self.show_browser.then_some(self.viewer_rect).flatten(),
                self.browser.viewer_focus,
            ),
            (
                self.show_results.then_some(self.results_rect).flatten(),
                self.document().results.focus_target(),
            ),
        ];
        let focused = context
            .memory(|memory| memory.focused())
            .and_then(|id| context.read_response(id))
            .map(|response| response.rect.center());
        let mut targets = vec![None];
        let mut current = 0;
        for (rect, target) in areas {
            if let (Some(rect), Some(target)) = (rect, target) {
                if focused.is_some_and(|point| rect.contains(point)) {
                    current = targets.len();
                }
                targets.push(Some(target));
            }
        }
        let offset = if forward { 1 } else { targets.len() - 1 };
        if let Some(target) = targets[(current + offset) % targets.len()] {
            context.memory_mut(|memory| memory.request_focus(target));
        } else {
            self.document().focus_editor(context);
        }
    }

    fn complete_keyboard_chord(&mut self, context: &Context) -> bool {
        let prefix = self
            .key_prefix
            .filter(|(_, started)| started.elapsed() < Duration::from_secs(2));
        if let Some((prefix, _)) = prefix {
            let commands: &[(Key, Action)] = match prefix {
                KeyPrefix::Session => &[
                    (Key::C, Action::Connect),
                    (Key::D, Action::Disconnect),
                    (Key::E, Action::Reconnect),
                    (Key::A, Action::Cancel),
                    (Key::T, Action::Commit),
                    (Key::R, Action::Rollback),
                    (Key::O, Action::ReadOnly),
                ],
                KeyPrefix::Editor => &[
                    (Key::C, Action::CopyBookmarks),
                    (Key::D, Action::DeleteBookmarks),
                    (Key::X, Action::CutBookmarks),
                    (Key::Q, Action::Duplicate),
                    (Key::F, Action::OpenUnderCursor),
                    (Key::E, Action::Format),
                    (Key::S, Action::Editor(EditorCommand::SortLines)),
                    (Key::J, Action::Editor(EditorCommand::JoinLines)),
                    (Key::K, Action::Editor(EditorCommand::SplitLine)),
                    (Key::G, Action::Editor(EditorCommand::RemoveBlankLines)),
                    (
                        Key::H,
                        Action::Editor(EditorCommand::RemoveExcessBlankLines),
                    ),
                    (Key::O, Action::Editor(EditorCommand::TrimLeading)),
                    (Key::P, Action::Editor(EditorCommand::TrimExcess)),
                    (Key::R, Action::Editor(EditorCommand::TrimTrailing)),
                    (Key::B, Action::Editor(EditorCommand::FillColumn)),
                    (Key::M, Action::Editor(EditorCommand::NumberColumn)),
                    (Key::Y, Action::Editor(EditorCommand::AlignColumnLeft)),
                    (Key::V, Action::Editor(EditorCommand::AlignColumnCenter)),
                    (Key::W, Action::Editor(EditorCommand::AlignColumnRight)),
                    (Key::U, Action::Editor(EditorCommand::Untabify)),
                    (Key::T, Action::Editor(EditorCommand::TabifyAll)),
                    (Key::L, Action::Editor(EditorCommand::TabifyLeading)),
                    (Key::N, Action::Editor(EditorCommand::NormalizeKeywords)),
                    (Key::A, Action::Editor(EditorCommand::Capitalize)),
                    (Key::I, Action::Editor(EditorCommand::InvertCase)),
                    (Key::OpenBracket, Action::Editor(EditorCommand::ToggleFold)),
                    (
                        Key::CloseBracket,
                        Action::Editor(EditorCommand::ExpandFolds),
                    ),
                ],
                KeyPrefix::Files => &[
                    (Key::R, Action::Reload),
                    (Key::O, Action::RevealFile),
                    (Key::F, Action::FileSettings),
                    (Key::S, Action::Settings),
                    (Key::L, Action::ToggleDisplay(DisplayOption::LineNumbers)),
                    (Key::U, Action::ToggleDisplay(DisplayOption::Ruler)),
                    (Key::M, Action::ToggleDisplay(DisplayOption::ColumnMarkers)),
                    (Key::Y, Action::ToggleDisplay(DisplayOption::SyntaxGutter)),
                    (Key::G, Action::ToggleDisplay(DisplayOption::IndentGuides)),
                    (Key::I, Action::ToggleDisplay(DisplayOption::VisibleSpaces)),
                    (Key::B, Action::Editor(EditorCommand::ToggleColumnMode)),
                    (Key::N, Action::Editor(EditorCommand::SplitEditor)),
                    (Key::A, Action::About),
                ],
                KeyPrefix::Format => &[(Key::E, Action::FormatSettings)],
                KeyPrefix::Workspace => &[
                    (Key::A, Action::SaveWorkspaceAs),
                    (Key::C, Action::CopyWorkspace),
                    (Key::I, Action::QuickOpen),
                    (Key::L, Action::ClearWorkspace),
                    (Key::O, Action::OpenWorkspace),
                    (Key::Q, Action::QuickSave),
                    (Key::S, Action::SaveWorkspace),
                    (Key::T, Action::OpenAutosaved),
                    (Key::V, Action::PasteWorkspace),
                ],
            };
            for &(key, action) in commands {
                let pressed = context.input_mut(|input| {
                    keymap::consume_chord_key(input, Modifiers::NONE, key)
                        || keymap::consume_chord_key(input, Modifiers::CTRL, key)
                        || (matches!(prefix, KeyPrefix::Workspace)
                            && (keymap::consume_chord_key(input, Modifiers::SHIFT, key)
                                || keymap::consume_chord_key(
                                    input,
                                    Modifiers::CTRL | Modifiers::SHIFT,
                                    key,
                                )))
                        || (matches!(prefix, KeyPrefix::Format)
                            && (keymap::consume_chord_key(input, Modifiers::SHIFT, key)
                                || keymap::consume_chord_key(
                                    input,
                                    Modifiers::CTRL | Modifiers::SHIFT,
                                    key,
                                )))
                });
                if pressed {
                    self.key_prefix = None;
                    if self.enabled(action) {
                        self.action(action, context);
                    }
                    return true;
                }
            }
        } else {
            self.key_prefix = None;
        }
        false
    }

    fn keyboard_chord(&mut self, context: &Context) -> bool {
        if self.complete_keyboard_chord(context) {
            return true;
        }
        for (key, modifiers, prefix) in [
            (Key::D, Modifiers::CTRL, KeyPrefix::Session),
            (Key::K, Modifiers::CTRL, KeyPrefix::Editor),
            (
                Key::K,
                Modifiers::CTRL | Modifiers::SHIFT,
                KeyPrefix::Format,
            ),
            (Key::Q, Modifiers::CTRL, KeyPrefix::Files),
            (
                Key::W,
                Modifiers::CTRL | Modifiers::SHIFT,
                KeyPrefix::Workspace,
            ),
        ] {
            if context.input_mut(|input| editor::consume_exact_key(input, modifiers, key)) {
                self.key_prefix = Some((prefix, Instant::now()));
                context.request_repaint_after(Duration::from_secs(2));
                self.complete_keyboard_chord(context);
                return true;
            }
        }
        false
    }
}

impl eframe::App for App {
    fn logic(&mut self, context: &Context, _: &mut eframe::Frame) {
        self.collect_events(context);
        self.collect_grid_transfer(context);
        self.collect_connection_password(context);
        self.collect_source_control();
        self.collect_print_events(context);
        if let Some(matches) = self
            .file_search
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            self.file_matches = matches;
            self.file_search = None;
            self.notice(format!("{} matching lines", self.file_matches.len()));
        }
        if self.dirty_snapshot {
            let remaining = AUTOSAVE_INTERVAL.saturating_sub(self.last_snapshot.elapsed());
            if remaining.is_zero() {
                self.autosave();
            }
            if self.dirty_snapshot {
                context.request_repaint_after(
                    AUTOSAVE_INTERVAL.saturating_sub(self.last_snapshot.elapsed()),
                );
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.desktop(ui);
    }
}

impl App {
    fn suspend_background_focus(&mut self, context: &Context) {
        if !self.dialog_open() {
            return;
        }
        let focused = context.memory(|memory| {
            memory
                .top_modal_layer()
                .is_none()
                .then(|| memory.focused())
                .flatten()
        });
        if let Some(focused) = focused
            && context
                .read_response(focused)
                .is_none_or(|response| response.layer_id.order < egui::Order::Foreground)
        {
            self.dialog_return_focus.get_or_insert(focused);
            context.memory_mut(|memory| memory.surrender_focus(focused));
        }
    }

    fn desktop(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        if !self.dialog_open()
            && context.memory(|memory| memory.top_modal_layer().is_none())
            && let Some(focused) = self.dialog_return_focus.take()
        {
            context.memory_mut(|memory| memory.request_focus(focused));
        }
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, ui.visuals().extreme_bg_color);
        if context.input(|input| input.viewport().close_requested()) && !self.allow_exit {
            context.send_viewport_cmd(ViewportCommand::CancelClose);
            self.ask_exit(&context);
        }
        self.apply_editor_context(&context);
        self.shortcuts(&context);
        self.suspend_background_focus(&context);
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
        if self.window_document_name != self.document().name() {
            self.window_document_name = self.document().name().to_owned();
            context.send_viewport_cmd(ViewportCommand::Title(format!(
                "SQLTools — {}",
                self.window_document_name
            )));
        }
        Panel::top("menu")
            .resizable(false)
            .frame(toolbar_frame(ui, 1))
            .show(ui, |ui| self.menu(ui));
        if self.preferences.settings.show_file_toolbar {
            Panel::top("file-toolbar")
                .resizable(false)
                .frame(toolbar_frame(ui, 2))
                .show(ui, |ui| self.file_toolbar(ui));
        }
        if self.preferences.settings.show_connection_toolbar
            || self.preferences.settings.show_sql_toolbar
        {
            Panel::top("session-toolbar")
                .resizable(false)
                .frame(toolbar_frame(ui, 2))
                .show(ui, |ui| self.toolbar(ui));
        }
        if self.preferences.settings.show_status_bar {
            Panel::bottom("status")
                .resizable(false)
                .frame(bar_frame(ui, 7, 2))
                .show(ui, |ui| self.status(ui));
        }
        let auto_hide_strip = self
            .show_browser
            .then(|| self.auto_hide_strip(ui))
            .flatten();
        self.docked_panels(ui);
        self.results_rect = if self.show_results {
            let max = ui.available_height() * 0.65;
            Some(
                Panel::bottom(("results", self.preferences.settings.classic_layout))
                    .default_size(if self.preferences.settings.classic_layout {
                        (ui.available_height() * 0.32).clamp(120.0, 235.0)
                    } else {
                        235.0
                    })
                    .size_range(100.0..=max.max(100.0))
                    .resizable(true)
                    .frame(Frame::new().fill(ui.visuals().extreme_bg_color))
                    .show(ui, |ui| self.result_panel(ui))
                    .response
                    .rect,
            )
        } else {
            None
        };
        egui::CentralPanel::default()
            .frame(Frame::new().fill(ui.visuals().extreme_bg_color))
            .show(ui, |ui| self.editor_panel(ui));
        self.show_auto_hide_panel(&context, auto_hide_strip);
        self.show_floating_side_tabs(&context);
        self.suspend_background_focus(&context);
        self.dialogs(&context);
        self.diagram.show(&context, self.worker.as_ref());
        if !self.dialog_open() && self.dialog_return_focus.is_some() {
            context.request_repaint();
        }
    }
}

fn direct_shortcuts() -> impl IntoIterator<Item = (Modifiers, Key, Action)> {
    [
        (Modifiers::COMMAND, Key::N, Action::New),
        (Modifiers::COMMAND, Key::O, Action::Open),
        (Modifiers::COMMAND, Key::S, Action::Save),
        (Modifiers::ALT | Modifiers::SHIFT, Key::S, Action::SaveAll),
        (
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::S,
            Action::SaveAs,
        ),
        (
            Modifiers::CTRL,
            Key::W,
            Action::Editor(EditorCommand::SelectWord),
        ),
        (
            Modifiers::COMMAND,
            Key::L,
            Action::Editor(EditorCommand::SelectLine),
        ),
        (
            Modifiers::COMMAND,
            Key::I,
            Action::Editor(EditorCommand::Indent),
        ),
        (
            Modifiers::COMMAND,
            Key::U,
            Action::Editor(EditorCommand::Unindent),
        ),
        (
            Modifiers::COMMAND,
            Key::T,
            Action::Editor(EditorCommand::InsertTimestamp),
        ),
        (
            Modifiers::NONE,
            Key::F8,
            Action::Editor(EditorCommand::StreamMode),
        ),
        (
            Modifiers::NONE,
            Key::F6,
            Action::Editor(EditorCommand::FocusOtherPane),
        ),
        (
            Modifiers::SHIFT,
            Key::F6,
            Action::Editor(EditorCommand::FocusOtherPane),
        ),
        (
            Modifiers::ALT,
            Key::PageDown,
            Action::Editor(EditorCommand::FocusOtherPane),
        ),
        (
            Modifiers::ALT,
            Key::PageUp,
            Action::Editor(EditorCommand::FocusOtherPane),
        ),
        (Modifiers::NONE, Key::F7, Action::CycleResultTab(true)),
        (Modifiers::SHIFT, Key::F7, Action::CycleResultTab(false)),
        (Modifiers::CTRL, Key::F6, Action::CycleFocus(true)),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::F6,
            Action::CycleFocus(false),
        ),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::F8,
            Action::Editor(EditorCommand::ToggleColumnMode),
        ),
        (Modifiers::COMMAND, Key::F, Action::Find),
        (
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::F,
            Action::FindFiles,
        ),
        (Modifiers::COMMAND, Key::G, Action::GoTo),
        (
            Modifiers::CTRL,
            Key::CloseBracket,
            Action::Editor(EditorCommand::FindMatch),
        ),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::CloseBracket,
            Action::Editor(EditorCommand::SelectMatch),
        ),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::CloseCurlyBracket,
            Action::Editor(EditorCommand::SelectMatch),
        ),
        (Modifiers::COMMAND, Key::Slash, Action::Comment),
        (Modifiers::CTRL, Key::F4, Action::Close),
        (Modifiers::ALT | Modifiers::SHIFT, Key::F4, Action::CloseAll),
        (
            Modifiers::CTRL,
            Key::Tab,
            Action::SwitchWindow(WindowSwitch::Last),
        ),
        (
            Modifiers::CTRL,
            Key::PageDown,
            Action::SwitchWindow(WindowSwitch::Next),
        ),
        (
            Modifiers::CTRL,
            Key::PageUp,
            Action::SwitchWindow(WindowSwitch::Previous),
        ),
        (Modifiers::COMMAND, Key::H, Action::Find),
        (Modifiers::NONE, Key::F3, Action::FindNext),
        (Modifiers::SHIFT, Key::F3, Action::FindPrevious),
        (Modifiers::CTRL, Key::F3, Action::FindSelected(true)),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::F3,
            Action::FindSelected(false),
        ),
        (Modifiers::COMMAND, Key::R, Action::Redo),
        (Modifiers::ALT, Key::Backspace, Action::Undo),
        (
            Modifiers::CTRL,
            Key::Y,
            Action::Editor(EditorCommand::DeleteLine),
        ),
        (Modifiers::COMMAND, Key::Space, Action::Complete),
        (
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::Space,
            Action::Autocomplete,
        ),
        (Modifiers::CTRL, Key::Enter, Action::Run),
        (Modifiers::NONE, Key::F10, Action::Run),
        (Modifiers::ALT, Key::F10, Action::Run),
        (Modifiers::CTRL, Key::F10, Action::RunStep),
        (Modifiers::NONE, Key::F5, Action::Script),
        (Modifiers::CTRL, Key::F5, Action::RunFrom),
        (Modifiers::NONE, Key::F9, Action::Explain),
        (Modifiers::NONE, Key::F11, Action::QuickQuery),
        (Modifiers::CTRL, Key::F11, Action::QuickCount),
        (Modifiers::NONE, Key::F12, Action::FindObject),
        (Modifiers::CTRL, Key::F12, Action::LoadDdl),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::F12,
            Action::LoadDdl,
        ),
        (Modifiers::ALT, Key::F12, Action::LoadDdl),
        (Modifiers::NONE, Key::F4, Action::NextError),
        (Modifiers::SHIFT, Key::F4, Action::PreviousError),
        (Modifiers::NONE, Key::Escape, Action::Cancel),
        (Modifiers::CTRL, Key::F2, Action::ToggleBookmark),
        (Modifiers::NONE, Key::F2, Action::NextBookmark),
        (Modifiers::NONE, Key::F1, Action::Help),
        (Modifiers::SHIFT, Key::F2, Action::PreviousBookmark),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::F2,
            Action::ClearBookmarks,
        ),
        (
            Modifiers::ALT,
            Key::Num3,
            Action::ShowSide(SideTab::Objects),
        ),
        (
            Modifiers::ALT,
            Key::Num2,
            Action::ShowSide(SideTab::Properties),
        ),
        (
            Modifiers::ALT,
            Key::Num4,
            Action::ShowSide(SideTab::Outline),
        ),
        (
            Modifiers::ALT,
            Key::Num9,
            Action::ShowSide(SideTab::OpenFiles),
        ),
        (Modifiers::ALT, Key::Num0, Action::ShowSide(SideTab::Files)),
        (Modifiers::ALT, Key::Num1, Action::ShowSide(SideTab::Viewer)),
        (
            Modifiers::ALT,
            Key::Num7,
            Action::ShowResults(ResultTab::Find),
        ),
        (
            Modifiers::ALT,
            Key::Num8,
            Action::ShowResults(ResultTab::History),
        ),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::ArrowDown,
            Action::Lower,
        ),
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::ArrowUp,
            Action::Upper,
        ),
        (
            Modifiers::CTRL,
            Key::ArrowUp,
            Action::Editor(EditorCommand::ScrollUp),
        ),
        (
            Modifiers::CTRL,
            Key::ArrowDown,
            Action::Editor(EditorCommand::ScrollDown),
        ),
    ]
}

fn toolbar_frame(ui: &Ui, vertical: i8) -> Frame {
    let frame = bar_frame(ui, 4, vertical);
    if ui.visuals().dark_mode {
        frame
    } else {
        frame.fill(Color32::WHITE)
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

impl App {
    fn menu(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            ui.menu_button("File", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("New", Action::New),
                        ("Open…", Action::Open),
                        ("Reload", Action::Reload),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[("Close", Action::Close), ("Close All", Action::CloseAll)],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Save", Action::Save),
                        ("Save As…", Action::SaveAs),
                        ("Save All", Action::SaveAll),
                    ],
                );
                ui.separator();
                self.menu_entries(ui, &context, &[("Move / Rename…", Action::Move)]);
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Show File Location", Action::RevealFile),
                        ("Copy File Location", Action::CopyFileLocation),
                        ("Properties…", Action::FileSettings),
                        ("Compare Worksheet…", Action::Diff),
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
                            ("Open Quick Save…", Action::QuickOpen),
                            ("Open Autosaved Workspace", Action::OpenAutosaved),
                            ("Quick Save", Action::QuickSave),
                            ("Copy Workspace", Action::CopyWorkspace),
                            ("Paste Workspace", Action::PasteWorkspace),
                        ],
                    )
                });
                ui.separator();
                self.print_menu(ui, PrintTarget::Worksheet);
                ui.separator();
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
                ui.menu_button("Recent Workspaces", |ui| {
                    for path in self.preferences.recent_workspaces.clone() {
                        let name = path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy();
                        if ui
                            .button(name)
                            .on_hover_text(path.display().to_string())
                            .clicked()
                        {
                            self.request_workspace(path);
                            ui.close();
                        }
                    }
                });
                ui.separator();
                self.menu_entries(ui, &context, &[("Exit", Action::Exit)]);
            });
            ui.menu_button("Edit", |ui| self.edit_menu(ui, &context));
            ui.menu_button("View", |ui| {
                let settings = &mut self.preferences.settings;
                let mut changed = ui
                    .checkbox(&mut settings.show_file_toolbar, "File Toolbar")
                    .changed()
                    | ui.checkbox(&mut settings.show_sql_toolbar, "SQL Toolbar")
                        .changed()
                    | ui.checkbox(&mut settings.show_connection_toolbar, "Connection Toolbar")
                        .changed();
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Object Viewer", Action::ShowSide(SideTab::Viewer)),
                        ("Properties", Action::ShowSide(SideTab::Properties)),
                        ("Object List", Action::ShowSide(SideTab::Objects)),
                        ("Code Outline", Action::ShowSide(SideTab::Outline)),
                        ("Find in Files Output", Action::ShowResults(ResultTab::Find)),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("File Panel", Action::ShowSide(SideTab::Files)),
                        ("Locate Active Worksheet", Action::LocateWorksheet),
                        ("Open Files", Action::ShowSide(SideTab::OpenFiles)),
                        ("History", Action::ShowResults(ResultTab::History)),
                        ("Bind Variables", Action::ShowResults(ResultTab::Binds)),
                    ],
                );
                ui.separator();
                changed |= ui
                    .checkbox(&mut self.preferences.settings.show_status_bar, "Status Bar")
                    .changed();
                ui.checkbox(&mut self.show_browser, "Side Panel");
                if ui.checkbox(&mut self.preferences.settings.classic_layout, "Classic Layout (SQLTools 2.0)")
                    .on_hover_text("Group files on the left and object details on the right when there is room.")
                    .changed()
                {
                    self.show_browser = true;
                    changed = true;
                }
                ui.checkbox(&mut self.show_results, "Results Panel");
                ui.menu_button("Code Folding", |ui| {
                    self.menu_entries(
                        ui,
                        &context,
                        &[
                            (
                                "Toggle Fold at Cursor",
                                Action::Editor(EditorCommand::ToggleFold),
                            ),
                            ("Collapse All", Action::Editor(EditorCommand::CollapseFolds)),
                            ("Expand All", Action::Editor(EditorCommand::ExpandFolds)),
                        ],
                    );
                });
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Next Work Area", Action::CycleFocus(true)),
                        ("Previous Work Area", Action::CycleFocus(false)),
                    ],
                );
                if changed {
                    self.persist_preferences();
                }
            });
            ui.menu_button("Search", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Find / Replace…", Action::Find),
                        ("Find Next", Action::FindNext),
                        ("Find Previous", Action::FindPrevious),
                        ("Find Selected", Action::FindSelected(true)),
                        ("Find Selected Backward", Action::FindSelected(false)),
                    ],
                );
                ui.separator();
                self.menu_entries(ui, &context, &[("Go to Line…", Action::GoTo)]);
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Toggle Bookmark", Action::ToggleBookmark),
                        ("Next Bookmark", Action::NextBookmark),
                        ("Previous Bookmark", Action::PreviousBookmark),
                        ("Remove All Bookmarks", Action::ClearBookmarks),
                    ],
                );
                ui.separator();
                for (title, set) in [
                    ("Set Numbered Bookmark", true),
                    ("Go to Numbered Bookmark", false),
                ] {
                    ui.menu_button(title, |ui| {
                        for index in 0..10 {
                            let action = if set {
                                Action::SetNumberedBookmark(index)
                            } else {
                                Action::GoToNumberedBookmark(index)
                            };
                            let label = self.document().sheet.numbered_bookmarks[index]
                                .map_or_else(
                                    || index.to_string(),
                                    |line| format!("{index}   Line {line}"),
                                );
                            self.menu_entries(ui, &context, &[(&label, action)]);
                        }
                    });
                }
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Find Match", Action::Editor(EditorCommand::FindMatch)),
                        (
                            "Find Match & Select",
                            Action::Editor(EditorCommand::SelectMatch),
                        ),
                        ("Find in Files…", Action::FindFiles),
                    ],
                );
            });
            ui.menu_button("Text", |ui| self.text_menu(ui, &context));
            ui.menu_button("Text/Format", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Format SQL", Action::Format),
                        ("Format Settings…", Action::FormatSettings),
                    ],
                );
                self.text_format_menu(ui, &context);
                ui.separator();
                self.encoding_menu(ui);
                if let Some(action) =
                    open_files::line_ending_menu(ui, self.document().sheet.line_ending)
                {
                    self.action(action, &context);
                }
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
                        ("Reconnect", Action::Reconnect),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Cancel", Action::Cancel),
                        ("Abandon Connection…", Action::AbandonConnection),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[("Commit", Action::Commit), ("Rollback", Action::Rollback)],
                );
                ui.separator();
                self.menu_entries(ui, &context, &[("Refresh Objects", Action::Refresh)]);
                ui.separator();
                self.menu_toggle(
                    ui,
                    &context,
                    "Read Only",
                    Action::ReadOnly,
                    self.session.read_only,
                );
                self.menu_toggle(
                    ui,
                    &context,
                    "Enable DBMS Output",
                    Action::OutputOn,
                    self.session.dbms_output,
                );
                self.menu_toggle(
                    ui,
                    &context,
                    "Enable Session Statistics",
                    Action::Stats,
                    self.preferences.settings.session_statistics,
                );
                self.menu_entries(
                    ui,
                    &context,
                    &[("Configure Statistics…", Action::ConfigureStats)],
                );
            });
            ui.menu_button("Script", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Execute Current", Action::Run),
                        ("Execute and Step", Action::RunStep),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Execute", Action::Script),
                        ("Execute from Cursor Position", Action::RunFrom),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Quick Query", Action::QuickQuery),
                        ("Quick Count", Action::QuickCount),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Next Error", Action::NextError),
                        ("Previous Error", Action::PreviousError),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Find Object", Action::FindObject),
                        ("Load DDL Script", Action::LoadDdl),
                        ("Explain Plan", Action::Explain),
                    ],
                );
                ui.separator();
                self.menu_toggle(
                    ui,
                    &context,
                    "Halt Execution on Errors",
                    Action::HaltOnError,
                    self.preferences.settings.halt_on_error,
                );
                self.menu_toggle(
                    ui,
                    &context,
                    "Enable Substitution Variables",
                    Action::ToggleSubstitution,
                    self.session.substitution,
                );
            });
            ui.menu_button("Tools", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Extract Schema DDL…", Action::Extract),
                        ("Schema Extraction Settings…", Action::ExtractSettings),
                        ("Table Transformation Helper…", Action::TransformTable),
                        ("Schema Diagram…", Action::SchemaDiagram),
                        ("Recycle Bin", Action::RecycleBin),
                        ("Application Launcher…", Action::Launcher),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Settings…", Action::Settings),
                        ("Open Settings Folder", Action::OpenSettingsFolder),
                    ],
                );
            });
            ui.menu_button("Window", |ui| {
                self.menu_entries(
                    ui,
                    &context,
                    &[
                        ("Cascade", Action::ArrangeWindows(WindowLayout::Cascade)),
                        (
                            "Tile Horizontally",
                            Action::ArrangeWindows(WindowLayout::Horizontal),
                        ),
                        (
                            "Tile Vertically",
                            Action::ArrangeWindows(WindowLayout::Vertical),
                        ),
                        ("Arrange Icons", Action::ArrangeIcons),
                        (
                            "Maximize Worksheet",
                            Action::ArrangeWindows(WindowLayout::Tabbed),
                        ),
                    ],
                );
                ui.separator();
                self.menu_entries(
                    ui,
                    &context,
                    &[("Split", Action::Editor(EditorCommand::SplitEditor))],
                );
                self.keyboard_menu(ui);
                ui.separator();
                let mut active = self.active;
                for (index, document) in self.documents.iter().enumerate() {
                    if ui
                        .selectable_value(&mut active, index, document.name())
                        .clicked()
                    {
                        ui.close();
                    }
                }
                if self.active != active {
                    self.activate_document(active);
                    self.document().focus_editor(&context);
                }
            });
            ui.menu_button("Help", |ui| {
                self.menu_entries(ui, &context, &[("Help Topics", Action::Help)]);
                if ui.button("SQLTools on the Web").clicked() {
                    ui.close();
                    context.open_url(egui::OpenUrl::new_tab("https://sqltools.net/"));
                }
                ui.separator();
                self.menu_entries(ui, &context, &[("About SQLTools", Action::About)]);
                if ui.button("Explore more developer tools").clicked() {
                    ui.close();
                    context.open_url(egui::OpenUrl::new_tab(DEVELOPER_TOOLS_URL));
                }
            });
        });
    }

    fn menu_entries(&mut self, ui: &mut Ui, context: &Context, entries: &[(&str, Action)]) {
        for &(label, action) in entries {
            if self.action_button(ui, label, action).clicked() {
                ui.close();
                self.action(action, context);
            }
        }
    }

    fn menu_toggle(
        &mut self,
        ui: &mut Ui,
        context: &Context,
        label: &str,
        action: Action,
        checked: bool,
    ) {
        let mut checked = checked;
        if ui
            .add_enabled(
                self.enabled(action),
                egui::Checkbox::new(&mut checked, label),
            )
            .changed()
        {
            ui.close();
            self.action(action, context);
        }
    }

    fn action_button(&self, ui: &mut Ui, label: &str, action: Action) -> egui::Response {
        let button = egui::Button::new(label);
        let shortcut = self.shortcut_label(ui.ctx(), action);
        let button = if let Some(shortcut) = shortcut {
            button.shortcut_text(shortcut)
        } else {
            button
        };
        ui.add_enabled(self.enabled(action), button)
    }

    fn shortcut_label(
        &self,
        context: &Context,
        action: Action,
    ) -> Option<std::borrow::Cow<'_, str>> {
        if self.keymap.is_some() {
            return self.custom_shortcut_label(action).map(Into::into);
        }
        let chord = match action {
            Action::RevealFile => "Ctrl+Q, O",
            Action::Reload => "Ctrl+Q, R",
            Action::FileSettings => "Ctrl+Q, F",
            Action::Format => "Ctrl+K, E",
            Action::FormatSettings => "Ctrl+Shift+K, E",
            _ => "",
        };
        if !chord.is_empty() {
            return Some(chord.into());
        }
        let common = match action {
            Action::Cut => (Modifiers::COMMAND, Key::X),
            Action::Copy => (Modifiers::COMMAND, Key::C),
            Action::Paste => (Modifiers::COMMAND, Key::V),
            Action::Undo => (Modifiers::COMMAND, Key::Z),
            Action::PasteRing => (Modifiers::COMMAND | Modifiers::SHIFT, Key::V),
            Action::Editor(EditorCommand::SelectAll) => (Modifiers::COMMAND, Key::A),
            Action::Close if cfg!(target_os = "macos") => (Modifiers::COMMAND, Key::W),
            Action::Print(_, PrintMode::Print) => (Modifiers::COMMAND, Key::P),
            Action::Print(_, PrintMode::Preview) => (Modifiers::COMMAND | Modifiers::SHIFT, Key::P),
            _ => {
                let (_, modifiers, key) =
                    direct_shortcuts()
                        .into_iter()
                        .find_map(|(modifiers, key, command)| {
                            (action == command
                                && !(matches!(action, Action::Run) && key == Key::Enter))
                                .then_some((command, modifiers, key))
                        })?;
                (modifiers, key)
            }
        };
        Some(
            context
                .format_shortcut(&egui::KeyboardShortcut::new(common.0, common.1))
                .into(),
        )
    }

    fn enabled(&self, action: Action) -> bool {
        match action {
            Action::ToggleSubstitution => self.job.is_none(),
            Action::SchemaDiagram => {
                self.job.is_none() && self.session.connection.is_some() && self.diagram.can_open()
            }
            Action::Commit
            | Action::Rollback
            | Action::ReadOnly
            | Action::OutputOn
            | Action::Ping
            | Action::Disconnect
            | Action::Refresh
            | Action::Explain
            | Action::Extract
            | Action::TransformTable
            | Action::QuickQuery
            | Action::QuickCount
            | Action::FindObject
            | Action::LoadDdl
            | Action::RecycleBin => self.job.is_none() && self.session.connection.is_some(),
            Action::Run | Action::RunFrom | Action::RunStep | Action::Script | Action::Connect => {
                self.job.is_none()
            }
            Action::Cancel => self.job.is_some(),
            Action::Reconnect => self.session.can_reconnect,
            Action::AbandonConnection => self.job.is_some() || self.session.connection.is_some(),
            Action::Reload
            | Action::Move
            | Action::RevealFile
            | Action::LocateWorksheet
            | Action::CopyFileLocation => self.document().sheet.path.is_some(),
            Action::OpenAutosaved => self
                .recovery_file
                .as_ref()
                .is_some_and(|file| file.path().is_file()),
            Action::GoToNumberedBookmark(index) => {
                self.document().sheet.numbered_bookmarks[index].is_some()
            }
            Action::CloseOthers => self.documents.len() > 1,
            Action::ArrangeIcons => self.workbook.has_minimized(),
            Action::SwitchWindow(_) => self.documents.len() > 1,
            _ => true,
        }
    }

    fn file_toolbar(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        egui::ScrollArea::horizontal()
            .id_salt("file-tools")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for (index, hint, action) in [
                        (NEW_FILE_ICON, "New", Action::New),
                        (OPEN_FOLDER_ICON, "Open…", Action::Open),
                        (2, "Save", Action::Save),
                        (3, "Save All", Action::SaveAll),
                        (4, "Open Workspace…", Action::OpenWorkspace),
                        (5, "Save Workspace", Action::SaveWorkspace),
                        (6, "Open Snapshot", Action::QuickOpen),
                        (7, "Quick Save Snapshot", Action::QuickSave),
                        (8, "File Panel", Action::ShowSide(SideTab::Files)),
                        (
                            9,
                            "Locate Active Worksheet in File Panel",
                            Action::LocateWorksheet,
                        ),
                        (10, "Cut", Action::Cut),
                        (11, "Copy", Action::Copy),
                        (12, "Paste", Action::Paste),
                        (13, "Undo", Action::Undo),
                        (14, "Redo", Action::Redo),
                        (15, "Find", Action::Find),
                        (16, "Replace", Action::Find),
                        (17, "Find Next", Action::FindNext),
                        (18, "Find Previous", Action::FindPrevious),
                        (19, "Find in Files", Action::FindFiles),
                        (20, "Comment / Uncomment", Action::Comment),
                        (22, "Lowercase", Action::Lower),
                        (23, "Uppercase", Action::Upper),
                        (25, "Expand Template or Complete", Action::Complete),
                        (26, "Toggle Bookmark", Action::ToggleBookmark),
                        (27, "Next Bookmark", Action::NextBookmark),
                        (28, "Previous Bookmark", Action::PreviousBookmark),
                        (29, "Remove All Bookmarks", Action::ClearBookmarks),
                    ] {
                        if matches!(index, 4 | 6 | 8 | 10 | 13 | 15 | 20 | 26) {
                            ui.separator();
                        }
                        if self
                            .icons
                            .button(ui, Toolbar::File, index, hint, self.enabled(action))
                        {
                            self.action(action, &context);
                        }
                    }
                });
            });
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        egui::ScrollArea::horizontal()
            .id_salt("session-tools")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    if self.preferences.settings.show_connection_toolbar {
                        self.connection_toolbar(ui, &context);
                    }
                    if !self.preferences.settings.show_sql_toolbar {
                        return;
                    }
                    if self.preferences.settings.show_connection_toolbar {
                        ui.separator();
                    }
                    for (index, hint, action) in [
                        (0, "Cancel", Action::Cancel),
                        (1, "Commit", Action::Commit),
                        (2, "Rollback", Action::Rollback),
                        (3, "Execute Current (F10)", Action::Run),
                        (4, "Execute and Step (Ctrl+F10)", Action::RunStep),
                        (5, "Execute Script (F5)", Action::Script),
                        (7, "Next Error (F4)", Action::NextError),
                        (8, "Previous Error (Shift+F4)", Action::PreviousError),
                        (9, "Object List (Alt+3)", Action::ShowSide(SideTab::Objects)),
                        (10, "Explain Plan (F9)", Action::Explain),
                        (11, "Find Object (F12)", Action::FindObject),
                        (12, "DBMS Output", Action::OutputOn),
                        (13, "Session Statistics", Action::Stats),
                    ] {
                        if matches!(index, 3 | 7 | 9 | 12) {
                            ui.separator();
                        }
                        if self
                            .icons
                            .button(ui, Toolbar::Sql, index, hint, self.enabled(action))
                        {
                            self.action(action, &context);
                        }
                    }
                });
            });
    }

    fn connection_toolbar(&mut self, ui: &mut Ui, context: &Context) {
        for (index, hint, action) in [
            (0, "Connect…", Action::Connect),
            (1, "Disconnect", Action::Disconnect),
            (2, "Reconnect", Action::Reconnect),
        ] {
            if self
                .icons
                .button(ui, Toolbar::Connection, index, hint, self.enabled(action))
            {
                self.action(action, context);
            }
        }
        ui.separator();
        let description = self
            .session
            .connection
            .as_deref()
            .unwrap_or("Not connected");
        let response = ui.add(egui::Button::new(description).min_size(egui::vec2(230.0, 21.0)));
        if response
            .on_hover_text("Select an Oracle connection")
            .clicked()
        {
            self.action(Action::Connect, context);
        }
        ui.separator();
        if self.icons.button(
            ui,
            Toolbar::Connection,
            4,
            "Read Only",
            self.enabled(Action::ReadOnly),
        ) {
            self.action(Action::ReadOnly, context);
        }
    }

    fn status(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let connected = self.session.connection.is_some();
            let color = if connected {
                Color32::from_rgb(34, 132, 90)
            } else {
                ui.visuals().weak_text_color()
            };
            let (light, _) = ui.allocate_exact_size(egui::vec2(8.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(light.center(), 3.0, color);
            ui.label(
                self.session
                    .connection
                    .as_deref()
                    .unwrap_or("Not connected"),
            );
            if self.session.read_only {
                ui.label("Read only");
            }
            if self.session.autocommit {
                ui.label("Autocommit ON");
            }
            if self.session.unconfirmed_write {
                ui.label("Previous write unconfirmed")
                    .on_hover_text("Check the outcome in Oracle before submitting it again.");
            }
            if self.session.pending_transaction {
                ui.label("Transaction pending");
            }
            ui.separator();
            let document = self.document();
            let (line, column) = document.editor.line_column;
            let position = egui::WidgetText::from(
                RichText::new(format!("Ln {line}, Col {column}"))
                    .monospace()
                    .small(),
            )
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            // Allow for glyph overhang and rounding at fractional display scales.
            let inset = 2.0;
            let space = ui.available_width()
                - position.size().x.ceil()
                - ui.spacing().item_spacing.x
                - inset;
            if space > 0.0 {
                ui.scope(|ui| {
                    ui.set_max_width(space);
                    let message = if let Some(job) = &self.job {
                        ui.spinner();
                        if let Some((written, total)) = job.export_progress {
                            egui::Label::new(format!("Exporting results: {written} / {total} rows"))
                        } else {
                            egui::Label::new(job.label)
                        }
                    } else {
                        egui::Label::new(&self.output_status)
                    };
                    ui.add(message.truncate());
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(inset);
                ui.label(position);
                let encoding = editor::FILE_ENCODINGS
                    .iter()
                    .find(|(value, _)| *value == document.sheet.encoding)
                    .map_or("", |(_, label)| *label);
                for field in [
                    document.editor.selection_mode(),
                    document.sheet.line_ending.label(),
                    encoding,
                    "Oracle",
                ] {
                    let width = ui
                        .painter()
                        .layout_no_wrap(
                            field.to_owned(),
                            egui::TextStyle::Body.resolve(ui.style()),
                            ui.visuals().text_color(),
                        )
                        .size()
                        .x;
                    if ui.available_width() < width + 24.0 {
                        break;
                    }
                    ui.separator();
                    ui.label(field);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_status_messages_leave_the_cursor_position_visible() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.output_status = "Operation completed. ".repeat(50);
        app.document_mut().editor.line_column = (12345, 678);
        for width in [390.0, 1024.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 23.0));
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut frame = context.run_ui(input, |ui| app.status(ui));
            frame.textures_delta.clear();
            assert!(
                frame.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.text() == "Ln 12345, Col 678"
                    && !text.galley.elided && screen.contains_rect(text.visual_bounding_rect()))
                }),
                "cursor position clipped at {width}"
            );
        }
    }

    fn control_key() -> Modifiers {
        Modifiers {
            ctrl: true,
            command: !cfg!(target_os = "macos"),
            ..Modifiers::NONE
        }
    }

    fn press(app: &mut App, context: &Context, key: Key, modifiers: Modifiers) {
        shortcut_frame(app, context, vec![key_press(key, modifiers)]);
    }

    fn key_press(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn shortcut_frame(app: &mut App, context: &Context, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        context
            .run_ui(raw, |ui| app.shortcuts(ui.ctx()))
            .textures_delta
            .clear();
    }

    #[test]
    fn updates_the_native_window_title_only_when_the_worksheet_name_changes() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let titles = |app: &mut App| {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| app.desktop(ui));
            output.textures_delta.clear();
            std::mem::take(
                &mut output
                    .viewport_output
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .commands,
            )
            .into_iter()
            .filter_map(|command| match command {
                ViewportCommand::Title(title) => Some(title),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        assert_eq!(titles(&mut app), ["SQLTools — Untitled"]);
        assert!(titles(&mut app).is_empty());
        app.new_document(String::new(), Some("Named worksheet".into()));
        assert_eq!(titles(&mut app), ["SQLTools — Named worksheet"]);
        assert!(titles(&mut app).is_empty());
    }

    #[test]
    fn formatting_chords_accept_native_control_flags_and_consume_the_continuation_text() {
        const SOURCE: &str = "select id from demo;";
        for source in [
            None,
            Some(include_str!("../../assets/classic.keymap")),
            Some(include_str!("../../assets/classic-microsoft.keymap")),
        ] {
            for ctrl in [Modifiers::CTRL, Modifiers::CTRL | Modifiers::COMMAND] {
                let context = Context::default();
                let mut app = App::initialize(&context, None, Vec::new());
                app.keymap = source.map(|source| keymap_settings::load_keymap(source).unwrap().0);
                app.document_mut().sheet.text = SOURCE.into();
                shortcut_frame(
                    &mut app,
                    &context,
                    vec![
                        key_press(Key::K, ctrl | Modifiers::SHIFT),
                        key_press(Key::E, Modifiers::SHIFT),
                        egui::Event::Text("E".into()),
                    ],
                );
                assert!(app.format_options.is_some());
                assert_eq!(app.document().sheet.text, SOURCE);
                assert!(
                    !context.input(|input| input.events.contains(&egui::Event::Text("E".into())))
                );

                app.format_options = None;
                press(&mut app, &context, Key::K, ctrl);
                shortcut_frame(
                    &mut app,
                    &context,
                    vec![
                        key_press(Key::E, Modifiers::NONE),
                        egui::Event::Text("e".into()),
                        egui::Event::Text("later input".into()),
                    ],
                );
                assert_eq!(app.document().sheet.text, "select id\nfrom demo;");
                assert_eq!(
                    context.input(|input| input.events.clone()),
                    vec![egui::Event::Text("later input".into())]
                );
            }
        }
    }

    #[test]
    fn classic_display_chords_update_the_same_settings_as_the_view_menu() {
        let storage = tempfile::tempdir().unwrap();
        let modifiers = [Modifiers::CTRL, Modifiers::CTRL | Modifiers::COMMAND];
        for (index, ctrl) in modifiers.into_iter().enumerate() {
            let context = Context::default();
            let path = storage.path().join(index.to_string());
            std::fs::create_dir(&path).unwrap();
            let mut app = App::initialize(&context, Some(path.clone()), Vec::new());
            if index != 0 {
                let classic = include_str!("../../assets/classic.keymap");
                app.keymap = Some(keymap_settings::load_keymap(classic).unwrap().0);
            }
            for (key, option) in [
                (Key::L, DisplayOption::LineNumbers),
                (Key::U, DisplayOption::Ruler),
                (Key::M, DisplayOption::ColumnMarkers),
                (Key::Y, DisplayOption::SyntaxGutter),
                (Key::G, DisplayOption::IndentGuides),
                (Key::I, DisplayOption::VisibleSpaces),
            ] {
                let before = *option.setting(&mut app.preferences.settings);
                press(&mut app, &context, Key::Q, ctrl);
                press(&mut app, &context, key, Modifiers::NONE);
                assert_eq!(*option.setting(&mut app.preferences.settings), !before);
            }
            let saved = std::fs::read(path.join("preferences.json")).unwrap();
            let mut restored: Preferences = serde_json::from_slice(&saved).unwrap();
            for (option, _) in DisplayOption::ITEMS {
                assert_eq!(
                    option.setting(&mut restored.settings),
                    option.setting(&mut app.preferences.settings)
                );
            }
        }
    }

    #[test]
    fn shift_format_chord_opens_settings_and_plain_chord_formats_the_worksheet() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let original = "select id from demo;";
        app.document_mut().sheet.text = original.into();
        let control = control_key();
        press(&mut app, &context, Key::K, control | Modifiers::SHIFT);
        press(&mut app, &context, Key::E, Modifiers::NONE);
        assert_eq!(
            app.format_options,
            Some(app.preferences.settings.formatting)
        );
        assert_eq!(app.document().sheet.text, original);

        app.format_options = None;
        press(&mut app, &context, Key::K, control);
        press(&mut app, &context, Key::E, Modifiers::NONE);
        assert_eq!(app.document().sheet.text, "select id\nfrom demo;");
        assert!(app.format_options.is_none());
    }

    #[test]
    fn bracket_shortcuts_jump_and_select_without_editing_the_worksheet() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let sql = "select f(q'[é) ]') from dual;";
        let opening = sql.find('(').unwrap();
        let closing = sql.rfind(')').unwrap();
        let document = app.document_mut();
        document.sheet.text = sql.to_owned();
        document.editor.select_bytes(sql, opening..opening);

        press(&mut app, &context, Key::CloseBracket, control_key());
        assert_eq!(
            script::char_to_byte(sql, app.document().editor.caret),
            closing
        );
        press(
            &mut app,
            &context,
            Key::CloseCurlyBracket,
            control_key() | Modifiers::SHIFT,
        );
        let selection = &app.document().editor.selection;
        assert_eq!(
            script::char_to_byte(sql, selection.start)..script::char_to_byte(sql, selection.end),
            opening..closing + 1
        );
        assert_eq!(app.document().sheet.text, sql);
        assert!(!app.document().sheet.modified);
    }

    #[test]
    fn classic_numbered_bookmarks_and_result_tabs_use_their_shortcuts() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let source = "select 1 from dual;\nselect 2 from dual;";
        app.new_document(source.into(), None);
        let line = source.find('\n').unwrap() + 1;
        app.document_mut().editor.select_bytes(source, line..line);
        press(
            &mut app,
            &context,
            Key::Num9,
            control_key() | Modifiers::SHIFT,
        );
        assert_eq!(app.document().sheet.numbered_bookmarks[9], Some(2));
        app.document_mut().editor.select_bytes(source, 0..0);
        press(&mut app, &context, Key::Num9, control_key());
        assert_eq!(app.document().editor.goto, Some(2));
        press(&mut app, &context, Key::F7, Modifiers::NONE);
        assert!(app.document().results.tab == ResultTab::Statistics);
        press(&mut app, &context, Key::F7, Modifiers::SHIFT);
        assert!(app.document().results.tab == ResultTab::Query);
    }
}
