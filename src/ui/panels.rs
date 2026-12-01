use std::{collections::BTreeSet, ops::RangeInclusive, path::PathBuf};

use eframe::egui::{self, Align, Color32, RichText, Sense, Ui, vec2};
use egui_extras::{Column as TableColumn, TableBuilder};

use crate::{
    oracle::{self, Bind, BindType, Cell, Grid, ObjectDetails, ObjectRef, Task},
    workspace,
};

use super::{App, Toolbar, bar_frame, theme::grid_font};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SideTab {
    #[default]
    Objects,
    Viewer,
    Outline,
    Files,
}

impl SideTab {
    fn title(self) -> &'static str {
        match self {
            Self::Objects => "Object List",
            Self::Viewer => "Object Viewer",
            Self::Outline => "Code Outline",
            Self::Files => "Files",
        }
    }
}

pub(super) struct Browser {
    pub tab: SideTab,
    pub schema: String,
    pub filter: String,
    pub kind: String,
    pub objects: Vec<ObjectRef>,
    pub schemas: Vec<String>,
    pub selected: BTreeSet<String>,
    pub details: Option<ObjectDetails>,
    pub details_tab: usize,
    folder: Option<PathBuf>,
    entries: Vec<PathBuf>,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            tab: SideTab::Objects,
            schema: String::new(),
            filter: String::new(),
            kind: "All".into(),
            objects: Vec::new(),
            schemas: Vec::new(),
            selected: BTreeSet::new(),
            details: None,
            details_tab: 0,
            folder: None,
            entries: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ResultTab {
    #[default]
    Query,
    Statistics,
    Output,
    Plan,
    History,
    Binds,
    Find,
}

impl ResultTab {
    const ALL: [Self; 7] = [
        Self::Query,
        Self::Statistics,
        Self::Plan,
        Self::Output,
        Self::History,
        Self::Binds,
        Self::Find,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Query => "Query Result",
            Self::Statistics => "Statistics",
            Self::Output => "Output",
            Self::Plan => "Explain Plan",
            Self::History => "History",
            Self::Binds => "Bind Variables",
            Self::Find => "Find in Files",
        }
    }

    fn icon(self) -> Option<usize> {
        match self {
            Self::Query => Some(0),
            Self::Statistics => Some(1),
            Self::Plan => Some(2),
            Self::Output => Some(3),
            Self::History => Some(4),
            Self::Binds => Some(5),
            Self::Find => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Results {
    pub tab: ResultTab,
    pub plan: Option<Grid>,
    pub statistics: Option<Grid>,
    output: Vec<(Option<usize>, String)>,
    grids: Vec<Grid>,
    active: usize,
    pivot: bool,
    grid_selection: Selection,
    bind_name: String,
    bind_value: String,
    bind_kind: BindType,
    bind_null: bool,
}

impl Results {
    pub(super) fn retain_cursors(&mut self, active: &[u64]) {
        for grid in &mut self.grids {
            if grid.more.is_some_and(|cursor| !active.contains(&cursor)) {
                grid.more = None;
            }
        }
    }

    pub(super) fn begin_run(&mut self) {
        self.output.clear();
        self.statistics = None;
        self.grids.clear();
        self.active = 0;
        self.grid_selection = Selection::default();
        self.tab = ResultTab::Output;
    }

    pub(super) fn push_output(&mut self, line: Option<usize>, text: String) {
        if self.output.len() >= 500 {
            self.output.remove(0);
        }
        self.output.push((line, text));
    }

    pub(super) fn add_grid(&mut self, mut grid: Grid, fetch: Option<usize>) {
        if let Some(index) = fetch
            && let Some(existing) = self.grids.get_mut(index)
        {
            if existing.rows.len() + grid.rows.len() > 25_000
                || existing.text_bytes() + grid.text_bytes() > 16 * 1024 * 1024
            {
                existing.rows = grid.rows;
                existing.title = "Query (latest page)".into();
            } else {
                existing.rows.append(&mut grid.rows);
            }
            existing.more = grid.more;
            self.active = index;
        } else {
            if self.grids.len() == 8 {
                self.grids.remove(0);
            }
            self.grids.push(grid);
            self.active = self.grids.len() - 1;
        }
        self.grid_selection = Selection::default();
        self.tab = ResultTab::Query;
    }
}

#[derive(Default)]
struct Selection {
    start: Option<(usize, usize)>,
    end: Option<(usize, usize)>,
}

impl Selection {
    fn select(&mut self, row: usize, col: usize, extend: bool) {
        if self.start.is_none() || !extend {
            self.start = Some((row, col));
        }
        self.end = Some((row, col));
    }

    fn ranges(&self) -> Option<(RangeInclusive<usize>, RangeInclusive<usize>)> {
        let (a, b) = (self.start?, self.end?);
        Some((a.0.min(b.0)..=a.0.max(b.0), a.1.min(b.1)..=a.1.max(b.1)))
    }

    fn contains(&self, row: usize, col: usize) -> bool {
        self.ranges()
            .is_some_and(|(rows, cols)| rows.contains(&row) && cols.contains(&col))
    }
}

enum ObjectAction {
    Describe(ObjectRef),
    Query(ObjectRef, bool),
    Ddl(ObjectRef),
    Transform(ObjectRef),
    Draft(String, String),
}

impl App {
    pub(super) fn transform_selected_table(&mut self) {
        let table = self
            .browser
            .objects
            .iter()
            .find(|object| object.kind == "TABLE" && self.browser.selected.contains(&object.name))
            .or_else(|| {
                self.browser
                    .details
                    .as_ref()
                    .map(|details| &details.object)
                    .filter(|object| object.kind == "TABLE")
            })
            .cloned();
        if let Some(table) = table {
            self.object_action(ObjectAction::Transform(table));
        } else {
            self.browser.tab = SideTab::Objects;
            self.show_browser = true;
            self.notice("Select a table in the Object List.");
        }
    }

    pub(super) fn jump_to_error(&mut self, forward: bool) {
        let document = self.document_mut();
        let current = document.editor.line_column.0;
        let mut lines = document.results.output.iter().filter_map(|(line, _)| *line);
        let destination = if forward {
            lines
                .clone()
                .find(|&line| line > current)
                .or_else(|| lines.clone().next())
        } else {
            lines
                .clone()
                .rev()
                .find(|&line| line < current)
                .or_else(|| lines.next_back())
        };
        if let Some(line) = destination {
            document.editor.goto = Some(line);
            document.results.tab = ResultTab::Output;
            self.show_results = true;
        } else {
            self.notice("No worksheet errors.");
        }
    }

    pub(super) fn object_at_cursor(&mut self, command: super::Action) {
        if self.session.connection.is_none() || self.job.is_some() {
            return;
        }
        let document = self.document();
        let text = &document.sheet.text;
        let caret = crate::script::char_to_byte(text, document.editor.caret);
        let token = crate::script::tokens(text).find(|token| {
            matches!(
                token.kind,
                crate::script::TokenKind::Word | crate::script::TokenKind::Identifier
            ) && (token.bytes.start..=token.bytes.end).contains(&caret)
        });
        let name = token.map(|token| {
            let name = &text[token.bytes];
            if name.starts_with('"') {
                name.trim_matches('"').replace("\"\"", "\"")
            } else {
                name.to_ascii_uppercase()
            }
        });
        let selected = self
            .browser
            .objects
            .iter()
            .find(|object| name.as_deref() == Some(&object.name))
            .or_else(|| {
                self.browser
                    .objects
                    .iter()
                    .find(|object| self.browser.selected.contains(&object.name))
            })
            .cloned();
        let Some(object) = selected else {
            self.notice(
                "Place the cursor on a loaded object name or select it in the Object List.",
            );
            return;
        };
        use super::Action as A;
        let action = match command {
            A::QuickQuery | A::QuickCount if object.has_rows() => {
                ObjectAction::Query(object, matches!(command, A::QuickCount))
            }
            A::FindObject => ObjectAction::Describe(object),
            A::LoadDdl => ObjectAction::Ddl(object),
            _ => {
                self.notice("Select a table, view, materialized view, or synonym.");
                return;
            }
        };
        self.object_action(action);
    }

    pub(super) fn side_panel(&mut self, ui: &mut Ui) {
        let tab = self.browser.tab;
        egui::Panel::bottom("browser-tabs")
            .resizable(false)
            .frame(bar_frame(ui, 4, 3))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (candidate, label) in [
                        (SideTab::Objects, "Objects"),
                        (SideTab::Viewer, "Viewer"),
                        (SideTab::Outline, "Outline"),
                        (SideTab::Files, "Files"),
                    ] {
                        ui.selectable_value(&mut self.browser.tab, candidate, label)
                            .on_hover_text(candidate.title());
                    }
                });
            });
        let title = if ui.visuals().dark_mode {
            ui.visuals().panel_fill
        } else {
            Color32::from_rgb(156, 180, 204)
        };
        bar_frame(ui, 6, 3).fill(title).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tab.title()).strong());
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button("×")
                        .on_hover_text("Hide side panel")
                        .clicked()
                    {
                        self.show_browser = false;
                    }
                });
            });
        });
        match tab {
            SideTab::Objects => self.object_list(ui),
            SideTab::Viewer => self.object_viewer(ui),
            SideTab::Outline => self.outline(ui),
            SideTab::Files => self.file_panel(ui),
        }
    }

    fn object_list(&mut self, ui: &mut Ui) {
        let connected = self.session.connection.is_some();
        let ready = self.job.is_none() && connected;
        let mut refresh = false;
        let mut schemas = false;
        bar_frame(ui, 7, 5).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Schema");
                let schema = ui
                    .add(egui::TextEdit::singleline(&mut self.browser.schema).desired_width(85.0));
                if schema.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && ready {
                    refresh = true;
                }
                if ui
                    .add_enabled(ready, egui::Button::new("…"))
                    .on_hover_text("Load schema list")
                    .clicked()
                {
                    schemas = true;
                }
                if ui
                    .add_enabled(ready, egui::Button::new("Refresh"))
                    .on_hover_text("Refresh objects")
                    .clicked()
                {
                    refresh = true;
                }
            });
            if !self.browser.schemas.is_empty() {
                egui::ComboBox::from_id_salt("schemas")
                    .selected_text(&self.browser.schema)
                    .width(145.0)
                    .show_ui(ui, |ui| {
                        for schema in &self.browser.schemas {
                            if ui
                                .selectable_label(self.browser.schema == *schema, schema)
                                .clicked()
                            {
                                self.browser.schema.clone_from(schema);
                                refresh = ready;
                            }
                        }
                    });
            }
            egui::ComboBox::from_id_salt("object-kind")
                .selected_text(&self.browser.kind)
                .width(145.0)
                .show_ui(ui, |ui| {
                    for &kind in oracle::OBJECT_TYPES {
                        if ui
                            .selectable_label(self.browser.kind == kind, kind)
                            .clicked()
                        {
                            self.browser.kind = kind.into();
                            refresh = ready;
                        }
                    }
                });
            let filter = ui.add(
                egui::TextEdit::singleline(&mut self.browser.filter)
                    .hint_text("Filter objects…")
                    .desired_width(f32::INFINITY),
            );
            if filter.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && ready {
                refresh = true;
            }
        });
        if schemas {
            self.submit(Task::Schemas, "Loading schemas");
        }
        if refresh {
            self.refresh_objects();
        }
        if !connected {
            ui.add_space(9.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(7.0);
                ui.label("Connect to browse Oracle objects.");
            });
            return;
        }

        let filter = self.browser.filter.to_uppercase();
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("objects")
            .show(ui, |ui| {
                for object in self
                    .browser
                    .objects
                    .iter()
                    .filter(|object| object.name.to_uppercase().contains(&filter))
                {
                    ui.push_id((&object.owner, &object.kind, &object.name), |ui| {
                        let marker = if object.status == "INVALID" {
                            "!"
                        } else {
                            "▪"
                        };
                        let text = format!("{marker}  {}", object.name);
                        let response =
                            ui.selectable_label(self.browser.selected.contains(&object.name), text);
                        if response.clicked() {
                            if !ui.input(|i| i.modifiers.command || i.modifiers.shift) {
                                self.browser.selected.clear();
                                self.browser.selected.insert(object.name.clone());
                            } else if !self.browser.selected.remove(&object.name) {
                                self.browser.selected.insert(object.name.clone());
                            }
                        }
                        if response.double_clicked() {
                            action = Some(ObjectAction::Describe(object.clone()));
                        }
                        response
                            .on_hover_text(format!(
                                "{} {} • {}",
                                object.kind,
                                object.identifier(),
                                object.status
                            ))
                            .context_menu(|ui| {
                                if ui.button("Show in Object Viewer").clicked() {
                                    action = Some(ObjectAction::Describe(object.clone()));
                                    ui.close();
                                }
                                if object.has_rows() {
                                    for (title, count) in [("Query", false), ("Quick Count", true)]
                                    {
                                        if ui.button(title).clicked() {
                                            action =
                                                Some(ObjectAction::Query(object.clone(), count));
                                            ui.close();
                                        }
                                    }
                                }
                                if ui.button("Load DDL").clicked() {
                                    action = Some(ObjectAction::Ddl(object.clone()));
                                    ui.close();
                                }
                                if ui.button("Copy Name").clicked() {
                                    ui.ctx().copy_text(object.identifier());
                                    ui.close();
                                }
                                if object.kind == "TABLE" {
                                    ui.separator();
                                    if ui.button("Create Transformation Script").clicked() {
                                        action = Some(ObjectAction::Transform(object.clone()));
                                        ui.close();
                                    }
                                    for (label, sql) in [
                                        (
                                            "Draft DROP",
                                            format!("DROP TABLE {};\n", object.identifier()),
                                        ),
                                        (
                                            "Draft TRUNCATE",
                                            format!("TRUNCATE TABLE {};\n", object.identifier()),
                                        ),
                                        (
                                            "Draft DELETE",
                                            format!(
                                                "DELETE FROM {}\nWHERE /* condition */;\n",
                                                object.identifier()
                                            ),
                                        ),
                                        (
                                            "Draft FLASHBACK",
                                            format!(
                                                "FLASHBACK TABLE {} TO BEFORE DROP;\n",
                                                object.identifier()
                                            ),
                                        ),
                                    ] {
                                        if ui.button(label).clicked() {
                                            action = Some(ObjectAction::Draft(label.into(), sql));
                                            ui.close();
                                        }
                                    }
                                }
                            });
                    });
                }
            });
        if let Some(action) = action {
            self.object_action(action);
        }
    }

    fn object_action(&mut self, action: ObjectAction) {
        match action {
            ObjectAction::Describe(object) => {
                self.submit(Task::Describe(object), "Describing object");
            }
            ObjectAction::Ddl(object) => {
                self.submit(Task::Ddl(vec![object]), "Loading DDL");
            }
            ObjectAction::Transform(object) => {
                self.submit(
                    Task::TransformTable(object),
                    "Preparing transformation script",
                );
            }
            ObjectAction::Query(object, count) => {
                let sql = if count {
                    object.count()
                } else {
                    object.query()
                };
                self.new_document(sql, Some(object.name));
                self.execute_worksheet(super::Action::Run);
            }
            ObjectAction::Draft(title, text) => self.new_document(text, Some(title)),
        }
    }

    fn object_viewer(&mut self, ui: &mut Ui) {
        let Some(details) = &self.browser.details else {
            ui.label("Choose an object from the Object List.");
            return;
        };
        let mut action = None;
        bar_frame(ui, 6, 4).show(ui, |ui| {
            ui.label(
                RichText::new(details.object.identifier())
                    .monospace()
                    .strong(),
            );
            ui.label(RichText::new(&details.object.kind).small());
            ui.horizontal(|ui| {
                if ui.small_button("Load DDL").clicked() {
                    action = Some(ObjectAction::Ddl(details.object.clone()));
                }
                if details.object.has_rows() && ui.small_button("Query").clicked() {
                    action = Some(ObjectAction::Query(details.object.clone(), false));
                }
            });
            egui::ComboBox::from_id_salt("object-section")
                .selected_text(
                    details
                        .sections
                        .get(self.browser.details_tab)
                        .map_or("Source", |grid| &grid.title),
                )
                .show_ui(ui, |ui| {
                    for (index, grid) in details.sections.iter().enumerate() {
                        ui.selectable_value(&mut self.browser.details_tab, index, &grid.title);
                    }
                    if !details.source.is_empty() {
                        ui.selectable_value(
                            &mut self.browser.details_tab,
                            details.sections.len(),
                            "Source",
                        );
                    }
                });
        });
        let mut selected = Selection::default();
        if let Some(grid) = details.sections.get(self.browser.details_tab) {
            if let Some(view) = show_grid(ui, "object-detail", grid, false, &mut selected) {
                self.cell_view = Some(view);
            }
        } else {
            egui::ScrollArea::both().show(ui, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&details.source).monospace()).selectable(true),
                );
            });
        }
        if let Some(action) = action {
            self.object_action(action);
        }
    }

    fn outline(&mut self, ui: &mut Ui) {
        let mut goto = None;
        let document = self.document();
        let outline = crate::script::outline(&document.sheet.text);
        if outline.is_empty() {
            ui.label("No declarations in this worksheet.");
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (line, name) in outline {
                if ui
                    .selectable_label(false, format!("{line:>4}  {name}"))
                    .clicked()
                {
                    goto = Some(line);
                }
            }
        });
        if goto.is_some() {
            self.document_mut().editor.goto = goto;
        }
    }

    fn file_panel(&mut self, ui: &mut Ui) {
        let mut open = None;
        let mut folder = None;
        bar_frame(ui, 6, 4).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("Open Folder…").clicked() {
                    folder = rfd::FileDialog::new().pick_folder();
                }
                if ui
                    .small_button("↑")
                    .on_hover_text("Parent folder")
                    .clicked()
                {
                    folder = self
                        .browser
                        .folder
                        .as_deref()
                        .and_then(std::path::Path::parent)
                        .map(Into::into);
                }
            });
            if let Some(path) = &self.browser.folder {
                ui.add(egui::Label::new(path.display().to_string()).truncate())
                    .on_hover_text(path.display().to_string());
            }
        });
        egui::ScrollArea::vertical().show(ui, |ui| {
            for path in &self.browser.entries {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                let directory = path.is_dir();
                let label = if directory {
                    format!("▸ {name}")
                } else {
                    format!("  {name}")
                };
                if ui.selectable_label(false, label).double_clicked() {
                    if directory {
                        folder = Some(path.clone());
                    } else {
                        open = Some(path.clone());
                    }
                }
            }
        });
        if let Some(path) = folder {
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    self.browser.entries = entries
                        .filter_map(Result::ok)
                        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                        .take(2_000)
                        .map(|entry| entry.path())
                        .collect();
                    self.browser.entries.sort();
                    self.browser.folder = Some(path);
                }
                Err(error) => self.notice(format!("Could not open folder: {error}")),
            }
        }
        if let Some(path) = open {
            self.open_file(path, None);
        }
    }

    pub(super) fn result_panel(&mut self, ui: &mut Ui) {
        ui.set_min_height(ui.available_height());
        let document_id = self.document().id;
        bar_frame(ui, 5, 4).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for tab in ResultTab::ALL {
                    let button = if let Some(image) = tab
                        .icon()
                        .and_then(|index| self.icons.image(Toolbar::Results, index))
                    {
                        egui::Button::image_and_text(image, tab.title())
                            .selected(self.document().results.tab == tab)
                    } else {
                        egui::Button::selectable(self.document().results.tab == tab, tab.title())
                    };
                    if ui.add(button).clicked() {
                        self.document_mut().results.tab = tab;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Hide results").clicked() {
                        self.show_results = false;
                    }
                });
            });
        });
        ui.push_id(document_id, |ui| match self.document().results.tab {
            ResultTab::Query => self.query_panel(ui),
            ResultTab::Output => self.output_panel(ui),
            ResultTab::Statistics => {
                if let Some(statistics) = self.document().results.statistics.as_ref() {
                    let mut selection = Selection::default();
                    if let Some(view) =
                        show_grid(ui, "statistics", statistics, false, &mut selection)
                    {
                        self.cell_view = Some(view);
                    }
                } else {
                    empty(ui, "Enable Session Statistics and execute a statement.");
                }
            }
            ResultTab::Plan => {
                if let Some(plan) = self.document().results.plan.as_ref() {
                    let mut selection = Selection::default();
                    if let Some(view) = show_grid(ui, "plan", plan, false, &mut selection) {
                        self.cell_view = Some(view);
                    }
                } else {
                    empty(ui, "Run Explain Plan (F9) to display the execution plan.");
                }
            }
            ResultTab::History => self.history_panel(ui),
            ResultTab::Binds => self.bind_panel(ui),
            ResultTab::Find => self.file_search_panel(ui),
        });
    }

    fn query_panel(&mut self, ui: &mut Ui) {
        let job_active = self.job.is_some();
        let connected = self.session.connection.is_some();
        let mut fetch = None;
        let results = &mut self.documents[self.active].results;
        if results.grids.is_empty() {
            empty(ui, "Execute a query (F10) to show rows here.");
            return;
        }
        bar_frame(ui, 6, 3).show(ui, |ui| {
            ui.horizontal(|ui| {
                if results.grids.len() > 1 {
                    egui::ComboBox::from_id_salt("result-set")
                        .selected_text(format!("Result {}", results.active + 1))
                        .show_ui(ui, |ui| {
                            for index in 0..results.grids.len() {
                                if ui
                                    .selectable_value(
                                        &mut results.active,
                                        index,
                                        format!("{} {}", index + 1, results.grids[index].title),
                                    )
                                    .changed()
                                {
                                    results.grid_selection = Selection::default();
                                }
                            }
                        });
                }
                let grid = &results.grids[results.active];
                ui.label(format!("{} rows", grid.rows.len()));
                if let Some(cursor) = grid.more
                    && ui
                        .add_enabled(!job_active && connected, egui::Button::new("Fetch More"))
                        .clicked()
                {
                    fetch = Some((results.active, cursor));
                }
                if ui.checkbox(&mut results.pivot, "Pivot").changed() {
                    results.grid_selection = Selection::default();
                }
                if ui.small_button("Copy").clicked()
                    && let Ok(data) = grid.text(b'\t')
                {
                    ui.ctx().copy_text(data);
                }
                if ui.small_button("Export…").clicked() {
                    export_grid(grid, b',');
                }
            });
        });
        let grid = &results.grids[results.active];
        if let Some(view) = show_grid(
            ui,
            "query-result",
            grid,
            results.pivot,
            &mut results.grid_selection,
        ) {
            self.cell_view = Some(view);
        }
        if let Some((index, cursor)) = fetch
            && self.submit(
                Task::Fetch {
                    cursor,
                    rows: self.preferences.settings.row_limit,
                },
                "Fetching rows",
            )
            && let Some(job) = &mut self.job
        {
            job.fetching = Some(index);
        }
    }

    pub(super) fn grid_menu(&mut self, ui: &mut Ui) {
        let mut insert = None;
        let results = &mut self.documents[self.active].results;
        if let Some(grid) = results.grids.get(results.active) {
            if ui.button("Copy Tab-Separated").clicked() {
                if let Ok(text) = grid.text(b'\t') {
                    ui.ctx().copy_text(text);
                }
                ui.close();
            }
            if ui.button("Export CSV…").clicked() {
                export_grid(grid, b',');
                ui.close();
            }
            if ui.button("Export TSV…").clicked() {
                export_grid(grid, b'\t');
                ui.close();
            }
            if ui.button("Open as Worksheet").clicked() {
                if let Ok(text) = grid.text(b'\t') {
                    insert = Some((text, "Query Result"));
                }
                ui.close();
            }
            if ui.button("Open as SQL INSERTs").clicked() {
                match grid_as_inserts(grid) {
                    Some(text) => insert = Some((text, "Result INSERTs")),
                    None => {
                        self.output_status =
                            "The selection contains values that cannot be written as SQL literals."
                                .into()
                    }
                }
                ui.close();
            }
            ui.checkbox(&mut results.pivot, "Pivot");
        } else {
            ui.label("Execute a query to work with the grid.");
        }
        if let Some((text, title)) = insert {
            self.new_document(text, Some(title.into()));
        }
    }

    fn output_panel(&mut self, ui: &mut Ui) {
        let mut goto = None;
        let results = &self.document().results;
        if results.output.is_empty() {
            empty(ui, "Messages from the current worksheet appear here.");
        }
        egui::ScrollArea::both()
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for (line, message) in &results.output {
                    if let Some(line) = line {
                        if ui.link(format!("Line {line}: {message}")).clicked() {
                            goto = Some(*line);
                        }
                    } else {
                        ui.add(
                            egui::Label::new(RichText::new(message).monospace()).selectable(true),
                        );
                    }
                }
            });
        if goto.is_some() {
            self.document_mut().editor.goto = goto;
        }
    }

    fn history_panel(&mut self, ui: &mut Ui) {
        let mut selected = None;
        let mut clear = false;
        ui.horizontal(|ui| {
            clear = ui.small_button("Clear History").clicked();
            ui.label(format!("{} statements", self.preferences.history.len()));
        });
        egui::ScrollArea::vertical().show(ui, |ui| {
            for item in self.preferences.history.iter().rev() {
                let sql = item.sql.lines().next().unwrap_or_default();
                let text = format!("{}   {sql}", item.time);
                if ui
                    .add(egui::Button::selectable(false, text))
                    .on_hover_text(format!("{}\n{}", item.summary, item.sql))
                    .double_clicked()
                {
                    selected = Some(item.sql.clone());
                }
            }
        });
        if clear {
            self.preferences.history.clear();
            self.persist_preferences();
        }
        if let Some(sql) = selected {
            self.new_document(sql, Some("History".into()));
        }
    }

    fn bind_panel(&mut self, ui: &mut Ui) {
        let results = &mut self.documents[self.active].results;
        let mut new = None;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut results.bind_name)
                    .desired_width(95.0)
                    .hint_text(":name"),
            );
            egui::ComboBox::from_id_salt("bind-type")
                .selected_text(format!("{:?}", results.bind_kind))
                .show_ui(ui, |ui| {
                    for kind in [
                        BindType::Text,
                        BindType::Number,
                        BindType::Binary,
                        BindType::Cursor,
                    ] {
                        ui.selectable_value(&mut results.bind_kind, kind, format!("{kind:?}"));
                    }
                });
            ui.checkbox(&mut results.bind_null, "NULL");
            ui.add_enabled(
                !results.bind_null,
                egui::TextEdit::singleline(&mut results.bind_value)
                    .desired_width(150.0)
                    .hint_text("Value"),
            );
            if ui
                .add_enabled(
                    self.job.is_none() && !results.bind_name.trim().is_empty(),
                    egui::Button::new("Set Bind"),
                )
                .clicked()
            {
                new = Some((
                    crate::script::bind_name(results.bind_name.trim()),
                    Bind {
                        kind: results.bind_kind,
                        text: (!results.bind_null).then(|| results.bind_value.clone()),
                    },
                ));
            }
        });
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (name, bind) in &self.binds {
                if ui
                    .selectable_label(
                        false,
                        format!(
                            ":{name}   {:?}   {}",
                            bind.kind,
                            bind.text.as_deref().unwrap_or("NULL")
                        ),
                    )
                    .clicked()
                {
                    results.bind_name.clone_from(name);
                    results.bind_kind = bind.kind;
                    results.bind_null = bind.text.is_none();
                    results.bind_value = bind.text.clone().unwrap_or_default();
                }
            }
        });
        if let Some((name, value)) = new {
            if self
                .worker
                .as_ref()
                .is_some_and(|worker| worker.set_bind(name.clone(), value.clone()))
            {
                self.binds.retain(|(existing, _)| existing != &name);
                self.binds.push((name, value));
                self.binds.sort_by(|left, right| left.0.cmp(&right.0));
            } else {
                self.notice("The Oracle worker could not update the bind.");
            }
        }
    }

    fn file_search_panel(&mut self, ui: &mut Ui) {
        if self.file_search.is_some() {
            ui.spinner();
            ui.label("Searching files…");
        }
        let mut selected = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (path, line, text) in &self.file_matches {
                let filename = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                let label = format!("{filename}:{line}   {text}");
                if ui
                    .selectable_label(false, label)
                    .on_hover_text(path.display().to_string())
                    .double_clicked()
                {
                    selected = Some((path.clone(), *line));
                }
            }
        });
        if let Some((path, line)) = selected {
            self.open_file(path, Some(line));
        }
    }
}

fn empty(ui: &mut Ui, message: &str) {
    ui.add_space(9.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(message).weak());
    });
}

fn show_grid(
    ui: &mut Ui,
    id: &str,
    grid: &Grid,
    pivot: bool,
    selection: &mut Selection,
) -> Option<(String, String)> {
    let mut cell_view = None;
    let row_count = if pivot {
        grid.columns.len()
    } else {
        grid.rows.len()
    };
    let column_count = if pivot {
        grid.rows.len().min(40)
    } else {
        grid.columns.len()
    };
    let mut copy_range = false;
    let height = ui.available_height();
    egui::ScrollArea::horizontal()
        .id_salt((id, "horizontal"))
        .max_height(height)
        .show(ui, |ui| {
            ui.set_height(height);
            let mut table = TableBuilder::new(ui)
                .id_salt(id)
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(Align::Center))
                .min_scrolled_height(0.0)
                .max_scroll_height((height - 22.0).max(0.0))
                .column(TableColumn::initial(if pivot { 150.0 } else { 48.0 }).at_least(40.0));
            for column in 0..column_count {
                let width = if !pivot && grid.columns[column].name.ends_with("OUTPUT") {
                    740.0
                } else {
                    135.0
                };
                table = table.column(TableColumn::initial(width).range(75.0..=1_500.0).clip(true));
            }
            table
                .header(18.0, |mut header| {
                    header.col(|ui| {
                        ui.label(RichText::new(if pivot { "Column" } else { "#" }).strong());
                    });
                    for column in 0..column_count {
                        header.col(|ui| {
                            let title = if pivot {
                                (column + 1).to_string()
                            } else {
                                grid.columns[column].name.clone()
                            };
                            let response = ui.label(RichText::new(title).strong());
                            if !pivot {
                                response.on_hover_text(&grid.columns[column].data_type);
                            }
                        });
                    }
                })
                .body(|body| {
                    body.rows(16.0, row_count, |mut row| {
                        let index = row.index();
                        row.col(|ui| {
                            let label = if pivot {
                                grid.columns[index].name.clone()
                            } else {
                                (index + 1).to_string()
                            };
                            ui.label(RichText::new(label).small().weak());
                        });
                        for column in 0..column_count {
                            row.col(|ui| {
                                let (r, c) = if pivot {
                                    (column, index)
                                } else {
                                    (index, column)
                                };
                                let Some(cell) = grid.rows.get(r).and_then(|row| row.get(c)) else {
                                    return;
                                };
                                let value = cell.text();
                                let max = value.floor_char_boundary(value.len().min(300));
                                let label = value[..max].lines().next().unwrap_or_default();
                                let size = vec2(ui.available_width().max(20.0), 15.0);
                                let (rect, hit) =
                                    ui.allocate_exact_size(size, Sense::click_and_drag());
                                if selection.contains(r, c) {
                                    ui.painter().rect_filled(
                                        rect,
                                        0.0,
                                        ui.visuals().selection.bg_fill,
                                    );
                                }
                                let color = if matches!(cell, Cell::Null) {
                                    ui.visuals().weak_text_color()
                                } else if matches!(cell, Cell::Unsupported(_)) {
                                    Color32::from_rgb(171, 88, 41)
                                } else {
                                    ui.visuals().text_color()
                                };
                                let (pos, align) = if matches!(cell, Cell::Number(_)) {
                                    (
                                        rect.right_center() - vec2(3.0, 0.0),
                                        egui::Align2::RIGHT_CENTER,
                                    )
                                } else {
                                    (
                                        rect.left_center() + vec2(3.0, 0.0),
                                        egui::Align2::LEFT_CENTER,
                                    )
                                };
                                ui.painter().text(pos, align, label, grid_font(), color);
                                if hit.clicked() {
                                    selection.select(r, c, ui.input(|i| i.modifiers.shift));
                                }
                                if hit.drag_started() {
                                    selection.select(r, c, false);
                                }
                                if hit.hovered()
                                    && ui.input(|i| {
                                        i.pointer.primary_down()
                                            && i.pointer.is_decidedly_dragging()
                                    })
                                {
                                    selection.select(r, c, true);
                                }
                                if hit.double_clicked() || hit.middle_clicked() {
                                    cell_view = Some((grid.columns[c].name.clone(), value.into()));
                                }
                                hit.context_menu(|ui| {
                                    if ui.button("View Value").clicked() {
                                        cell_view =
                                            Some((grid.columns[c].name.clone(), value.into()));
                                        ui.close();
                                    }
                                    if ui.button("Copy Value").clicked() {
                                        ui.ctx().copy_text(value.into());
                                        ui.close();
                                    }
                                    if ui.button("Copy Range").clicked() {
                                        copy_range = true;
                                        ui.close();
                                    }
                                });
                            });
                        }
                    });
                });
        });
    if copy_range && let Some((rows, columns)) = selection.ranges() {
        let data = rows
            .filter_map(|row| grid.rows.get(row))
            .map(|row| {
                columns
                    .clone()
                    .filter_map(|column| row.get(column))
                    .map(Cell::text)
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n");
        ui.ctx().copy_text(data);
    }
    cell_view
}

fn export_grid(grid: &Grid, delimiter: u8) {
    let ext = if delimiter == b',' { "csv" } else { "tsv" };
    if let Some(path) = rfd::FileDialog::new()
        .add_filter("Query results", &[ext])
        .set_file_name(format!("results.{ext}"))
        .save_file()
    {
        let result = grid
            .text(delimiter)
            .and_then(|text| workspace::write_atomic(&path, text.as_bytes()));
        let (title, message) = match result {
            Ok(()) => ("Export complete", format!("Saved {}", path.display())),
            Err(error) => ("Export failed", error.to_string()),
        };
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .show();
    }
}

fn grid_as_inserts(grid: &Grid) -> Option<String> {
    use std::fmt::Write;
    let columns = grid
        .columns
        .iter()
        .map(|column| {
            super::oracle::qualified_name("", &column.name)
                .trim_start_matches("\"\".")
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut sql = String::from("-- Replace target_table with the destination table.\n");
    for row in &grid.rows {
        let values = row
            .iter()
            .map(Cell::sql)
            .collect::<Option<Vec<_>>>()?
            .join(", ");
        writeln!(
            sql,
            "INSERT INTO target_table ({columns}) VALUES ({values});"
        )
        .ok()?;
    }
    Some(sql)
}
