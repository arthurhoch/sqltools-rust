mod object_reference;
mod object_tree;
mod query_grid;

pub(super) struct GridDrop(pub String);

use std::{collections::BTreeSet, ops::RangeInclusive, path::PathBuf, sync::Arc};

use eframe::egui::{self, Align, Color32, Id, RichText, Sense, Ui, vec2};
use egui_extras::{Column as TableColumn, TableBuilder};

use crate::{
    oracle::{
        self, Bind, BindType, Cell, Grid, GridFormat, GridView, ObjectDetails, ObjectRef, Task,
    },
    workspace,
};

use super::{App, Toolbar, bar_frame, theme::grid_font};
use query_grid::{GridEvent, GridState, OutputOptions, OutputRequest, Transfer};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SideTab {
    #[default]
    Objects,
    Viewer,
    Outline,
    Files,
    OpenFiles,
    Properties,
}

impl SideTab {
    fn title(self) -> &'static str {
        match self {
            Self::Objects => "Object List",
            Self::Viewer => "Object Viewer",
            Self::Outline => "Code Outline",
            Self::Files => "Files",
            Self::OpenFiles => "Open Files",
            Self::Properties => "Properties",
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
    pub selected: BTreeSet<usize>,
    pub details: Option<ObjectDetails>,
    pub description_destination: SideTab,
    pub details_tab: ObjectPage,
    outline: OutlineCache,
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
            description_destination: SideTab::Viewer,
            details_tab: ObjectPage::Tree,
            outline: OutlineCache::default(),
            folder: None,
            entries: Vec::new(),
        }
    }
}

impl Browser {
    pub(super) fn clear_connection(&mut self) {
        self.objects.clear();
        self.selected.clear();
        self.schemas.clear();
        self.schema.clear();
        self.details = None;
    }

    fn selected_objects(&self) -> impl Iterator<Item = &ObjectRef> {
        self.selected
            .iter()
            .filter_map(|&index| self.objects.get(index))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ObjectPage {
    Tree,
    Section(usize),
    Members,
    Source,
}

#[derive(Default)]
struct OutlineCache {
    document: Option<u64>,
    source: Arc<str>,
    snapshot: Arc<str>,
    items: Vec<crate::script::OutlineItem>,
}

impl OutlineCache {
    fn update(&mut self, document: u64, source: &str) {
        let same_document = self.document == Some(document);
        if same_document && self.source.as_ref() == source {
            return;
        }
        self.document = Some(document);
        self.source = Arc::from(source);
        if !same_document || self.items.is_empty() || crate::script::outline_is_complete(source) {
            self.items = crate::script::outline_items(source);
            self.snapshot = Arc::clone(&self.source);
        }
    }

    fn stale(&self) -> bool {
        !Arc::ptr_eq(&self.source, &self.snapshot)
    }

    fn current_offset(&self, offset: usize) -> Option<usize> {
        if !self.stale() {
            return Some(offset);
        }
        let prefix = self
            .snapshot
            .bytes()
            .zip(self.source.bytes())
            .take_while(|(old, new)| old == new)
            .count();
        if offset < prefix {
            return Some(offset);
        }
        let suffix = self.snapshot.as_bytes()[prefix..]
            .iter()
            .rev()
            .zip(self.source.as_bytes()[prefix..].iter().rev())
            .take_while(|(old, new)| old == new)
            .count();
        let from_end = self.snapshot.len() - offset;
        if from_end > suffix {
            return None;
        }
        let offset = self.source.len() - from_end;
        self.source.is_char_boundary(offset).then_some(offset)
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
    pub(super) plan_tree: Option<super::plan::PlanTree>,
    pub(super) statistics: super::statistics::Statistics,
    output: Vec<(Option<usize>, String)>,
    grids: Vec<Grid>,
    active: usize,
    pivot: bool,
    query_grid: GridState,
    pending_output: Option<OutputRequest>,
    bind_name: String,
    bind_value: String,
    bind_kind: BindType,
    bind_null: bool,
}

impl Results {
    pub(super) fn output_dialog_open(&self) -> bool {
        self.pending_output.is_some()
    }

    pub(super) fn cycle_tab(&mut self, forward: bool) {
        if let Some(current) = ResultTab::ALL.iter().position(|&tab| tab == self.tab) {
            let count = ResultTab::ALL.len();
            let offset = if forward { 1 } else { count - 1 };
            self.tab = ResultTab::ALL[(current + offset) % count];
        }
    }

    pub(super) fn has_grid_focus(&self, context: &egui::Context) -> bool {
        self.tab == ResultTab::Query && self.query_grid.has_focus(context)
    }

    pub(super) fn print_table(
        &self,
        selection: bool,
    ) -> Result<crate::printing::PrintTable, crate::printing::PrintError> {
        let grid = self
            .grids
            .get(self.active)
            .ok_or(crate::printing::PrintError::EmptyGrid)?;
        self.query_grid
            .print_table(GridView::new(grid, self.pivot), selection)
    }

    pub(super) fn retain_cursors(&mut self, active: &[u64]) {
        for grid in &mut self.grids {
            if grid.more.is_some_and(|cursor| !active.contains(&cursor)) {
                grid.more = None;
            }
        }
    }

    pub(super) fn begin_run(&mut self) {
        self.output.clear();
        self.statistics.clear_sample();
        self.grids.clear();
        self.active = 0;
        self.query_grid.reset_view();
        self.pending_output = None;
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
            existing.rows.append(&mut grid.rows);
            existing.more = grid.more;
            if self.active != index {
                self.query_grid.reset_view();
                self.pending_output = None;
                self.active = index;
            } else {
                self.query_grid.rows_appended(existing, self.pivot);
            }
        } else {
            if self.grids.len() == 8 {
                self.grids.remove(0);
            }
            self.grids.push(grid);
            self.active = self.grids.len() - 1;
            self.query_grid.reset_view();
            self.pending_output = None;
        }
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
    Describe(ObjectRef, SideTab),
    Query(ObjectRef, bool),
    Ddl(ObjectRef),
    Transform(ObjectRef),
    Draft(String, String),
    Manage(oracle::ObjectAdministration, Vec<ObjectRef>),
    Insert(String),
}

impl App {
    pub(super) fn transform_selected_table(&mut self) {
        let table = self
            .browser
            .selected_objects()
            .find(|object| object.kind == "TABLE")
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
        if self.session.connection.is_none() {
            if matches!(command, super::Action::FindObject) {
                self.notice("Connect to Oracle to describe an object.");
            }
            return;
        }
        if self.job.is_some() {
            self.notice("Oracle is busy.");
            return;
        }
        let document = self.document();
        let text = &document.sheet.text;
        let caret = crate::script::char_to_byte(text, document.editor.caret);
        if let Some(name) = object_reference::name_at(text, caret) {
            self.submit_object_lookup(name, command);
        } else {
            let selected = self.browser.selected_objects().next().cloned();
            if let Some(object) = selected {
                self.open_object(command, object);
            } else {
                self.notice("Place the cursor on an object name or select one in the Object List.");
            }
        }
    }

    pub(super) fn lookup_column_completions(&mut self) -> bool {
        let Some(source) = current_column_source(self.document()) else {
            return false;
        };
        if self.session.connection.is_some()
            && self.job.is_none()
            && let Some(name) = source.catalog
            && self.submit_object_lookup(name, super::Action::Autocomplete)
        {
            return true;
        }
        self.document_mut()
            .set_column_completions(source.names.iter().map(String::as_str));
        true
    }

    fn submit_object_lookup(&mut self, name: oracle::ObjectName, command: super::Action) -> bool {
        self.submit_object_lookup_for(self.document().id, name, command)
    }

    fn submit_object_lookup_for(
        &mut self,
        id: u64,
        name: oracle::ObjectName,
        command: super::Action,
    ) -> bool {
        if !self.submit_for_document(
            Task::ResolveObject { name: name.clone() },
            "Resolving Oracle object",
            id,
        ) {
            return false;
        }
        if let Some(job) = &mut self.job {
            job.object = Some(super::ObjectContinuation::Resolve {
                command,
                name,
                result: None,
            });
        }
        true
    }

    pub(super) fn use_resolved_object(
        &mut self,
        index: usize,
        command: super::Action,
        name: oracle::ObjectName,
        result: Option<oracle::ObjectResolution>,
    ) {
        use oracle::ResolvedTarget;
        if matches!(command, super::Action::Autocomplete) {
            if current_qualifier(&self.documents[index]).as_ref() != Some(&name) {
                return;
            }
            let Some(ResolvedTarget::Local(object)) = result.map(|result| result.target) else {
                self.notice("Column metadata is unavailable for that source.");
                return;
            };
            let id = self.documents[index].id;
            if self.submit_for_document(Task::ObjectColumns { object }, "Loading column names", id)
                && let Some(job) = &mut self.job
            {
                job.object = Some(super::ObjectContinuation::Columns(name));
            }
            return;
        }

        if result.is_none()
            && let Some(package) = name.owner
            && matches!(command, super::Action::FindObject | super::Action::LoadDdl)
        {
            let package = oracle::ObjectName {
                owner: None,
                name: package,
            };
            self.submit_object_lookup_for(self.documents[index].id, package, command);
            return;
        }
        let object = result.and_then(|result| {
            result.synonyms.into_iter().next().or(match result.target {
                ResolvedTarget::Local(object) => Some(object),
                _ => None,
            })
        });
        if let Some(object) = object {
            self.open_object(command, object);
        } else {
            self.notice("Oracle could not resolve an accessible object with that name.");
        }
    }

    fn open_object(&mut self, command: super::Action, object: ObjectRef) {
        use super::Action as A;
        let action = match command {
            A::QuickQuery | A::QuickCount if object.has_rows() => {
                ObjectAction::Query(object, matches!(command, A::QuickCount))
            }
            A::FindObject => ObjectAction::Describe(object, SideTab::Viewer),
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
                        (SideTab::OpenFiles, "Open Files"),
                        (SideTab::Properties, "Properties"),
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
            SideTab::OpenFiles => self.open_files_panel(ui),
            SideTab::Properties => self.object_properties(ui),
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
        let visible: Vec<_> = self
            .browser
            .objects
            .iter()
            .enumerate()
            .filter_map(|(index, object)| {
                (filter.is_empty() || object.name.to_uppercase().contains(&filter)).then_some(index)
            })
            .collect();
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("objects").show_rows(
            ui,
            row_height,
            visible.len(),
            |ui, rows| {
                for &index in &visible[rows] {
                    let object = self.browser.objects[index].clone();
                    ui.push_id((&object.owner, &object.kind, &object.name), |ui| {
                        let text = if object.status == "INVALID" {
                            format!("{} [invalid]", object.name)
                        } else {
                            object.name.clone()
                        };
                        let selected = self.browser.selected.contains(&index);
                        let button = self.icons.object(&object.kind).map_or_else(
                            || egui::Button::selectable(selected, &text),
                            |icon| egui::Button::image_and_text(icon, &text).selected(selected),
                        );
                        let response =
                            ui.add_sized([ui.available_width(), row_height], button.truncate());
                        if response.clicked() {
                            if !ui.input(|i| i.modifiers.command || i.modifiers.shift) {
                                self.browser.selected.clear();
                                self.browser.selected.insert(index);
                            } else if !self.browser.selected.remove(&index) {
                                self.browser.selected.insert(index);
                            }
                        }
                        if response.double_clicked() {
                            action =
                                Some(ObjectAction::Describe(object.clone(), SideTab::Properties));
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
                                    action = Some(ObjectAction::Describe(
                                        object.clone(),
                                        SideTab::Viewer,
                                    ));
                                    ui.close();
                                }
                                if ui.button("Properties").clicked() {
                                    action = Some(ObjectAction::Describe(
                                        object.clone(),
                                        SideTab::Properties,
                                    ));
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
                                let targets: Vec<_> = if self.browser.selected.contains(&index) {
                                    self.browser.selected_objects().cloned().collect()
                                } else {
                                    vec![object.clone()]
                                };
                                ui.menu_button("Manage Objects", |ui| {
                                    use oracle::ObjectAdministration as Operation;
                                    for operation in [
                                        Operation::Compile,
                                        Operation::Enable,
                                        Operation::Disable,
                                        Operation::Drop,
                                    ] {
                                        let supported =
                                            targets.iter().all(|object| operation.supports(object));
                                        if ui
                                            .add_enabled(
                                                supported,
                                                egui::Button::new(operation.label()),
                                            )
                                            .clicked()
                                        {
                                            action = Some(ObjectAction::Manage(
                                                operation,
                                                targets.clone(),
                                            ));
                                            ui.close();
                                        }
                                    }
                                });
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
            },
        );
        if let Some(action) = action {
            self.object_action(action);
        }
    }

    fn object_action(&mut self, action: ObjectAction) {
        match action {
            ObjectAction::Describe(object, destination) => {
                if self.submit(Task::Describe(object), "Describing object") {
                    self.browser.description_destination = destination;
                }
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
            ObjectAction::Manage(action, objects) => self.prepare_administration(action, objects),
            ObjectAction::Insert(text) => {
                let doc = self.document_mut();
                let source = &doc.sheet.text;
                let selection = crate::script::char_to_byte(source, doc.editor.selection.start)
                    ..crate::script::char_to_byte(source, doc.editor.selection.end);
                super::editor::replace_range(doc, selection, &text);
                self.dirty_snapshot = true;
            }
        }
    }

    pub(super) fn describe_selected_properties(&mut self) {
        let selected = self.browser.selected_objects().next().cloned();
        if let Some(object) = selected {
            self.object_action(ObjectAction::Describe(object, SideTab::Properties));
        }
    }

    fn object_properties(&mut self, ui: &mut Ui) {
        let Some(details) = &self.browser.details else {
            ui.label("Choose an object from the Object List.");
            return;
        };
        bar_frame(ui, 6, 4).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(details.object.identifier())
                        .strong()
                        .monospace(),
                )
                .selectable(true),
            );
            if ui.small_button("Object Viewer").clicked() {
                self.browser.tab = SideTab::Viewer;
            }
        });
        if details.properties.is_empty() {
            ui.label("No dictionary properties are visible for this object.");
            return;
        }
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::both()
            .id_salt("oracle-object-properties")
            .show_rows(ui, row_height, details.properties.len(), |ui, rows| {
                for (name, value) in &details.properties[rows] {
                    ui.horizontal(|ui| {
                        ui.add_sized([145.0, row_height], egui::Label::new(name).truncate())
                            .on_hover_text(name);
                        let value = if matches!(value, oracle::Cell::Null) {
                            "NULL"
                        } else {
                            value.text()
                        };
                        ui.add(egui::Label::new(value).truncate().selectable(true))
                            .on_hover_text(value)
                            .context_menu(|ui| {
                                if ui.button("Copy Value").clicked() {
                                    ui.ctx().copy_text(value.to_owned());
                                    ui.close();
                                }
                            });
                    });
                }
            });
    }

    fn object_viewer(&mut self, ui: &mut Ui) {
        let Some(details) = &self.browser.details else {
            ui.label("Choose an object from the Object List.");
            return;
        };
        let mut action = None;
        bar_frame(ui, 6, 4).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(details.object.identifier())
                        .monospace()
                        .strong(),
                )
                .selectable(true),
            );
            ui.label(RichText::new(&details.object.kind).small());
            ui.horizontal(|ui| {
                if ui.small_button("Load DDL").clicked() {
                    action = Some(ObjectAction::Ddl(details.object.clone()));
                }
                if details.object.has_rows() && ui.small_button("Query").clicked() {
                    action = Some(ObjectAction::Query(details.object.clone(), false));
                }
                if ui.small_button("Properties").clicked() {
                    self.browser.tab = SideTab::Properties;
                }
            });
            egui::ComboBox::from_id_salt("object-section")
                .selected_text(match self.browser.details_tab {
                    ObjectPage::Tree => "Object Tree",
                    ObjectPage::Section(index) => details
                        .sections
                        .get(index)
                        .map_or("Details", |grid| &grid.title),
                    ObjectPage::Members => "Package Members",
                    ObjectPage::Source => "Source",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.browser.details_tab,
                        ObjectPage::Tree,
                        "Object Tree",
                    );
                    for (index, grid) in details.sections.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.browser.details_tab,
                            ObjectPage::Section(index),
                            &grid.title,
                        );
                    }
                    if !details.package_members.is_empty() {
                        ui.selectable_value(
                            &mut self.browser.details_tab,
                            ObjectPage::Members,
                            "Package Members",
                        );
                    }
                    if !details.source.is_empty() {
                        ui.selectable_value(
                            &mut self.browser.details_tab,
                            ObjectPage::Source,
                            "Source",
                        );
                    }
                });
        });
        let mut selected = Selection::default();
        match self.browser.details_tab {
            ObjectPage::Tree => match object_tree::show(ui, &self.icons, details) {
                Some(object_tree::TreeAction::Insert(text)) => {
                    action = Some(ObjectAction::Insert(text))
                }
                Some(object_tree::TreeAction::Section(index)) => {
                    self.browser.details_tab = ObjectPage::Section(index)
                }
                None => {}
            },
            ObjectPage::Section(index) => {
                if let Some(grid) = details.sections.get(index)
                    && let Some(view) = show_grid(ui, "object-detail", grid, false, &mut selected)
                {
                    self.cell_view = Some(view);
                }
            }
            ObjectPage::Members => package_members(ui, details),
            ObjectPage::Source => {
                egui::ScrollArea::both().show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&details.source).monospace())
                            .selectable(true),
                    );
                });
            }
        }
        if let Some(action) = action {
            if matches!(action, ObjectAction::Insert(_)) {
                self.document().focus_editor(ui.ctx());
            }
            self.object_action(action);
        }
    }

    fn outline(&mut self, ui: &mut Ui) {
        let document = &mut self.documents[self.active];
        let text = &document.sheet.text;
        self.browser.outline.update(document.id, text);
        let outline = &self.browser.outline;
        let items = &outline.items;
        if items.is_empty() {
            ui.label("No statements or declarations in this outline.");
            return;
        }
        if outline.stale() {
            ui.label("Incomplete worksheet. Showing the previous outline.");
        }
        let row_height = ui.spacing().interact_size.y;
        let mut target = None;
        let mut toggle_fold = None;
        ui.push_id(document.id, |ui| {
            egui::ScrollArea::vertical().show_rows(ui, row_height, items.len(), |ui, rows| {
                for item in &items[rows] {
                    let indent = "  ".repeat(item.depth);
                    let label = format!("{:>4}  {indent}{}", item.line, item.label);
                    let response = ui.add(egui::Button::selectable(false, label).truncate());
                    response.context_menu(|ui| {
                        if ui
                            .add_enabled(
                                !outline.stale(),
                                egui::Button::new("Toggle Fold in Editor"),
                            )
                            .clicked()
                        {
                            toggle_fold = Some(item.line);
                            ui.close();
                        }
                    });
                    if response
                        .on_hover_ui(|ui| {
                            ui.set_max_width(420.0);
                            let source = outline.snapshot[item.bytes.clone()].trim_end();
                            let mut excerpt: String = source.chars().take(600).collect();
                            if excerpt.len() < source.len() {
                                excerpt.push('…');
                            }
                            ui.monospace(excerpt);
                        })
                        .clicked()
                    {
                        target = Some((item.line, outline.current_offset(item.bytes.start)));
                    }
                }
            });
        });
        if let Some((line, offset)) = target {
            if let Some(offset) = offset {
                document.editor.select_bytes(text, offset..offset);
                document.editor.goto = Some(document.editor.line_column.0);
            } else {
                document.editor.goto = Some(line.min(text.lines().count().max(1)));
            }
        }
        if let Some(line) = toggle_fold {
            document.editor.toggle_fold(text, line.saturating_sub(1));
        }
    }

    fn file_panel(&mut self, ui: &mut Ui) {
        let mut open = None;
        let mut folder = None;
        let mut source_control = None;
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
                let response = ui.selectable_label(false, label);
                if response.double_clicked() {
                    if directory {
                        folder = Some(path.clone());
                    } else {
                        open = Some(path.clone());
                    }
                }
                response.context_menu(|ui| {
                    if let Some(request) =
                        super::source_control::menu(ui, path, &self.preferences.settings)
                    {
                        source_control = Some(request);
                    }
                });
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
        if let Some(request) = source_control {
            self.run_source_control(ui.ctx(), request);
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
            ResultTab::Statistics => self.statistics_panel(ui),
            ResultTab::Plan => self.plan_panel(ui),
            ResultTab::History => self.history_panel(ui),
            ResultTab::Binds => self.bind_panel(ui),
            ResultTab::Find => self.file_search_panel(ui),
        });
    }

    fn statistics_panel(&mut self, ui: &mut Ui) {
        if ui.small_button("Configure…").clicked() {
            self.open_statistics_settings();
        }
        let display = &self.preferences.settings.statistics_display;
        let results = &mut self.documents[self.active].results;
        if let Some(statistics) = results.statistics.display(display) {
            if statistics.rows.is_empty() {
                empty(ui, "No statistics match the current settings.");
            } else {
                let mut selection = Selection::default();
                if let Some(view) = show_grid(ui, "statistics", statistics, false, &mut selection) {
                    self.cell_view = Some(view);
                }
            }
        } else {
            empty(ui, "Enable Session Statistics and execute a statement.");
        }
    }

    fn plan_panel(&mut self, ui: &mut Ui) {
        let results = &mut self.documents[self.active].results;
        if let Some(tree) = &mut results.plan_tree {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut tree.show_text, false, "Tree");
                ui.add_enabled_ui(results.plan.is_some(), |ui| {
                    ui.selectable_value(&mut tree.show_text, true, "Text");
                });
            });
            if !tree.show_text {
                tree.show(ui);
                return;
            }
        }
        if let Some(plan) = &results.plan {
            let mut selection = Selection::default();
            if let Some(view) = show_grid(ui, "plan", plan, false, &mut selection) {
                self.cell_view = Some(view);
            }
        } else {
            empty(ui, "Run Explain Plan (F9) to display the execution plan.");
        }
    }

    fn query_panel(&mut self, ui: &mut Ui) {
        let job_active = self.job.is_some();
        let connected = self.session.connection.is_some();
        let settings = self.grid_output_options();
        let mut fetch = None;
        let mut event = None;
        let results = &mut self.documents[self.active].results;
        if results.grids.is_empty() {
            empty(ui, "Execute a query (F10) to show rows here.");
            return;
        }
        bar_frame(ui, 6, 3).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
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
                                    results.query_grid.reset_view();
                                    results.pending_output = None;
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
                    results.query_grid.reset_orientation();
                }
                let view = GridView::new(grid, results.pivot);
                if ui.small_button("Find…").clicked() {
                    results.query_grid.open_search();
                }
                for (label, operation) in [("Copy", Transfer::Copy), ("Export…", Transfer::Export)]
                {
                    if ui
                        .small_button(label)
                        .on_hover_text("Hold Shift to choose a format for this action")
                        .clicked()
                    {
                        event = Some(GridEvent::Output(results.query_grid.request(
                            view,
                            operation,
                            settings.format,
                            settings.headers,
                            false,
                            ui.input(|input| input.modifiers.shift),
                        )));
                    }
                }
            });
        });
        let view = GridView::new(&results.grids[results.active], results.pivot);
        let orientation = if results.pivot {
            "query-pivot"
        } else {
            "query-result"
        };
        let grid_event = ui
            .push_id(results.active, |ui| {
                query_grid::show(ui, orientation, view, &mut results.query_grid, settings)
            })
            .inner;
        if let Some(event) = grid_event.or(event) {
            match event {
                GridEvent::Cell(title, value) => self.cell_view = Some((title, value)),
                GridEvent::Output(request) => self.perform_grid_output(ui.ctx(), request),
                GridEvent::Error(error) => self.notice(error),
            }
        }
        self.grid_output_dialog(ui.ctx());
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

    pub(super) fn handle_grid_find(&mut self, context: &egui::Context) -> bool {
        let results = &mut self.documents[self.active].results;
        self.show_results
            && results.tab == ResultTab::Query
            && results.query_grid.find_shortcuts(context)
    }

    pub(super) fn grid_menu(&mut self, ui: &mut Ui) {
        let mut options = self.grid_output_options();
        let results = &mut self.documents[self.active].results;
        let Some(grid) = results.grids.get(results.active) else {
            ui.label("Execute a query to work with the grid.");
            return;
        };
        let view = GridView::new(grid, results.pivot);
        let request = query_grid::output_menu(ui, view, &results.query_grid, options);
        if ui.button("Copy Column Header").clicked() {
            ui.ctx()
                .copy_text(results.query_grid.selected_headers(view));
            ui.close();
        }
        if ui.button("Copy All Column Headers").clicked() {
            ui.ctx().copy_text(view.column_list(&view.area()));
            ui.close();
        }
        if ui.button("Select All").clicked() {
            results.query_grid.select_all(view);
            ui.close();
        }
        if ui.button("Find in Grid…").clicked() {
            results.query_grid.open_search();
            results.tab = ResultTab::Query;
            self.show_results = true;
            ui.close();
        }
        ui.separator();
        if ui.button("Size Columns to Data").clicked() {
            results.query_grid.fit_columns(ui, view, true);
            ui.close();
        }
        if ui.button("Size Columns to Headers").clicked() {
            results.query_grid.fit_columns(ui, view, false);
            ui.close();
        }
        if ui.checkbox(&mut results.pivot, "Pivot").changed() {
            results.query_grid.reset_orientation();
        }
        ui.separator();
        ui.menu_button("Copy/Export Options", |ui| {
            grid_options(ui, &mut options);
        });
        ui.separator();
        self.print_menu(ui, super::PrintTarget::Grid);
        if options.format != self.preferences.settings.grid_output_format
            || options.headers != self.preferences.settings.grid_output_headers
        {
            self.preferences.settings.grid_output_format = options.format;
            self.preferences.settings.grid_output_headers = options.headers;
            self.persist_preferences();
        }
        if let Some(request) = request {
            self.perform_grid_output(ui.ctx(), request);
        }
    }

    fn grid_output_options(&self) -> OutputOptions {
        OutputOptions {
            format: self.preferences.settings.grid_output_format,
            headers: self.preferences.settings.grid_output_headers,
        }
    }

    fn perform_grid_output(&mut self, context: &egui::Context, mut request: OutputRequest) {
        if std::mem::take(&mut request.choose_format) {
            let results = &mut self.documents[self.active].results;
            results.pending_output = Some(request);
            results.tab = ResultTab::Query;
            self.show_results = true;
            return;
        }
        let results = &self.documents[self.active].results;
        let Some(grid) = results.grids.get(results.active) else {
            return;
        };
        let path = if matches!(request.operation, Transfer::Export) {
            let ext = request.format.extension();
            let Some(path) = rfd::FileDialog::new()
                .add_filter(request.format.label(), &[ext])
                .set_file_name(format!("results.{ext}"))
                .save_file()
            else {
                return;
            };
            Some(path)
        } else {
            None
        };
        let text = match request.render(grid) {
            Ok(text) => text,
            Err(error) => {
                self.notice(error.to_string());
                return;
            }
        };
        match request.operation {
            Transfer::Copy => context.copy_text(text),
            Transfer::Open => self.new_document(text, Some("Query Result".into())),
            Transfer::Export => {
                if let Some(path) = path {
                    match workspace::write_atomic(&path, text.as_bytes()) {
                        Ok(()) => self.notice(format!("Saved {}", path.display())),
                        Err(error) => self.notice(format!("Export failed. {error}")),
                    }
                }
            }
        }
    }

    fn grid_output_dialog(&mut self, context: &egui::Context) {
        let Some(mut request) = self.documents[self.active].results.pending_output.take() else {
            return;
        };
        let mut options = OutputOptions {
            format: request.format,
            headers: request.headers,
        };
        let mut accept = false;
        let mut cancel = false;
        let modal = egui::Modal::new(Id::unique("query-grid-output")).show(context, |ui| {
            ui.heading(request.operation.label());
            grid_options(ui, &mut options);
            ui.horizontal(|ui| {
                accept = ui.button(request.operation.label()).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        request.format = options.format;
        request.headers = options.headers;
        if accept {
            self.perform_grid_output(context, request);
        } else if !cancel && !modal.should_close() {
            self.documents[self.active].results.pending_output = Some(request);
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
                        BindType::Char,
                        BindType::Number,
                        BindType::BinaryFloat,
                        BindType::BinaryDouble,
                        BindType::Date,
                        BindType::Binary,
                        BindType::Clob,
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
                let name = crate::script::bind_name(results.bind_name.trim());
                let length = self
                    .binds
                    .iter()
                    .find(|(existing, bind)| *existing == name && bind.kind == results.bind_kind)
                    .and_then(|(_, bind)| bind.length);
                new = Some((
                    name,
                    Bind {
                        kind: results.bind_kind,
                        text: (!results.bind_null).then(|| results.bind_value.clone()),
                        length,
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

fn current_qualifier(document: &super::Document) -> Option<oracle::ObjectName> {
    current_column_source(document)?.catalog
}

fn current_column_source(document: &super::Document) -> Option<object_reference::ColumnSource> {
    let text = &document.sheet.text;
    let caret = crate::script::char_to_byte(text, document.editor.caret);
    object_reference::completion_source(text, caret)
}

pub(super) fn set_column_choices(
    document: &mut super::Document,
    source: &oracle::ObjectName,
    columns: &[String],
) {
    let Some(current) = current_column_source(document) else {
        return;
    };
    if current.catalog.as_ref() != Some(source) {
        return;
    }
    document.set_column_completions(current.names.iter().chain(columns).map(String::as_str));
}

fn empty(ui: &mut Ui, message: &str) {
    ui.add_space(9.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(message).weak());
    });
}

fn package_members(ui: &mut Ui, details: &ObjectDetails) {
    egui::ScrollArea::both()
        .id_salt("oracle-package-members")
        .show(ui, |ui| show_package_members(ui, details));
}

fn show_package_members(ui: &mut Ui, details: &ObjectDetails) {
    ui.push_id((&details.object.owner, &details.object.name), |ui| {
        for member in &details.package_members {
            let label = match &member.overload {
                Some(overload) => format!("{} (overload {overload})", member.name),
                None => member.name.clone(),
            };
            egui::CollapsingHeader::new(label)
                .id_salt(member.subprogram_id)
                .show(ui, |ui| {
                    if member.arguments.is_empty() {
                        ui.label("No parameters");
                    }
                    for argument in &member.arguments {
                        let text = if argument.position == 0 {
                            format!("RETURN {}", argument.data_type)
                        } else {
                            let name = argument.name.as_deref().unwrap_or("(unnamed)");
                            let default = if argument.defaulted { " DEFAULT" } else { "" };
                            format!(
                                "{name} {} {}{default}",
                                argument.direction, argument.data_type
                            )
                        };
                        ui.add(egui::Label::new(RichText::new(text).monospace()).selectable(true));
                    }
                });
        }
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

fn grid_options(ui: &mut Ui, options: &mut OutputOptions) {
    egui::ComboBox::from_id_salt("grid-output-format")
        .selected_text(options.format.label())
        .show_ui(ui, |ui| {
            for format in GridFormat::ALL {
                ui.selectable_value(&mut options.format, format, format.label());
            }
        });
    ui.checkbox(&mut options.headers, "Include Column Headers");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_cache_replaces_ranges_after_edits_and_tab_changes() {
        let mut outline = OutlineCache::default();
        outline.update(1, "select 1 from dual;");
        assert_eq!(outline.items[0].bytes.start, 0);

        outline.update(1, "-- ñ\nselect 1 from dual;");
        assert_eq!(outline.items[0].bytes.start, "-- ñ\n".len());

        outline.update(2, "delete from demo;");
        assert_eq!(outline.items[0].label, "delete from demo");
        outline.update(2, "");
        assert!(outline.items.is_empty());
    }

    #[test]
    fn outline_keeps_the_previous_snapshot_during_incomplete_edits() {
        let mut outline = OutlineCache::default();
        let original = "create package tools as procedure run; end tools;\n/";
        outline.update(1, original);
        assert_eq!(outline.items.len(), 2);
        let member = outline.items[1].bytes.start;

        outline.update(1, "create package tools as procedure incomplete(");
        assert!(outline.stale());
        assert_eq!(&*outline.snapshot, original);
        assert_eq!(outline.items[1].label, "PROCEDURE run");
        assert_eq!(outline.current_offset(0), Some(0));
        assert_eq!(outline.current_offset(member), Some(member));

        let prefix = "-- café\nselect broken(\n/\n";
        outline.update(1, &format!("{prefix}{original}"));
        assert!(outline.stale());
        assert_eq!(outline.current_offset(member), Some(prefix.len() + member));

        outline.update(
            1,
            "create package tools as procedure finished; end tools;\n/",
        );
        assert!(!outline.stale());
        assert_eq!(outline.items[1].label, "PROCEDURE finished");

        outline.update(2, "select unfinished(");
        assert!(!outline.stale());
        assert_eq!(outline.items.len(), 1);
        assert!(outline.items[0].label.starts_with("select"));
        outline.update(2, "");
        assert!(outline.items.is_empty());
    }

    #[test]
    fn fetching_preserves_early_rows_after_large_results() {
        let page = |start: usize| Grid {
            title: "Query".into(),
            columns: vec![oracle::Column {
                name: "ID".into(),
                data_type: "NUMBER".into(),
            }],
            rows: (start..start + 10_000)
                .map(|id| vec![Cell::Number(id.to_string())])
                .collect(),
            more: (start < 20_000).then_some(1),
        };
        let mut results = Results::default();
        results.add_grid(page(0), None);
        results.add_grid(page(10_000), Some(0));
        results.add_grid(page(20_000), Some(0));
        let grid = &results.grids[0];
        assert_eq!(grid.rows.len(), 30_000);
        assert_eq!(grid.rows[0][0].text(), "0");
        assert_eq!(grid.rows[29_999][0].text(), "29999");
        assert!(grid.more.is_none());
    }
}
