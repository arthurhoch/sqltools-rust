mod bind_variables;
mod file_panel;
mod floating;
mod grid_settings;
mod grid_style;
mod grid_transfer;
pub(super) use grid_settings::GridDialog;
mod object_reference;
mod object_tree;
mod outline;
mod query_grid;
mod result_tools;
#[cfg(test)]
mod sidebar_tests;
mod viewer;

pub(super) struct GridDrop(pub String);
pub(super) use grid_transfer::GridTransferJob;

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use eframe::egui::{self, Align, Color32, Id, RichText, Sense, Ui, vec2};
use egui_extras::{Column as TableColumn, TableBuilder};

use crate::oracle::{
    self, Bind, BindType, Cell, Grid, GridFormat, GridView, ObjectDetails, ObjectRef, Task,
};

use super::{App, Toolbar, bar_frame, print_dialog::PrintMode, theme::grid_font};
use floating::Placement;
use grid_transfer::GridTransfer;
use outline::OutlineCache;
use query_grid::{GridEvent, GridState, OutputOptions, OutputRequest, Transfer};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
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
    const ITEMS: [(Self, &'static str); 6] = [
        (Self::Objects, "Objects"),
        (Self::Viewer, "Viewer"),
        (Self::Outline, "Outline"),
        (Self::Files, "Files"),
        (Self::OpenFiles, "Open Files"),
        (Self::Properties, "Properties"),
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Objects => "Object List",
            Self::Viewer => "Object Viewer",
            Self::Outline => "Code Outline",
            Self::Files => "File Panel",
            Self::OpenFiles => "Open Files",
            Self::Properties => "Properties",
        }
    }
}

pub(super) struct Browser {
    pub tab: SideTab,
    left_tab: SideTab,
    right_tab: SideTab,
    placement: BTreeMap<SideTab, Placement>,
    floating_focus: Option<SideTab>,
    auto_hide_open: Option<SideTab>,
    pub schema: String,
    pub filter: String,
    focus_object_filter: bool,
    pub kind: String,
    pub objects: Vec<ObjectRef>,
    applied_filter: Option<String>,
    visible_objects: Arc<[usize]>,
    pub schemas: Vec<String>,
    pub selected: BTreeSet<usize>,
    focused_object: Option<(Id, usize)>,
    pub details: Option<ObjectDetails>,
    column_order: Option<Vec<usize>>,
    pub description_destination: SideTab,
    pub details_tab: ObjectPage,
    pub(super) tab_focus: Option<Id>,
    pub(super) viewer_focus: Option<Id>,
    pub(super) outline: OutlineCache,
    folder: Option<PathBuf>,
    files: file_panel::FileTree,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            tab: SideTab::Objects,
            left_tab: SideTab::Files,
            right_tab: SideTab::Viewer,
            placement: BTreeMap::new(),
            floating_focus: None,
            auto_hide_open: None,
            schema: String::new(),
            filter: String::new(),
            focus_object_filter: false,
            kind: "All".into(),
            objects: Vec::new(),
            applied_filter: None,
            visible_objects: Arc::default(),
            schemas: Vec::new(),
            selected: BTreeSet::new(),
            focused_object: None,
            details: None,
            column_order: None,
            description_destination: SideTab::Viewer,
            details_tab: ObjectPage::Tree,
            tab_focus: None,
            viewer_focus: None,
            outline: OutlineCache::default(),
            folder: None,
            files: file_panel::FileTree::default(),
        }
    }
}

impl Browser {
    pub(super) fn set_details(&mut self, details: ObjectDetails) {
        self.details_tab = ObjectPage::Tree;
        self.column_order = None;
        self.details = Some(details);
    }

    pub(super) fn replace_objects(&mut self, objects: Vec<ObjectRef>) {
        self.objects = objects;
        self.applied_filter = None;
        self.visible_objects = Arc::default();
        self.selected.clear();
        self.focused_object = None;
    }

    // Keep source indices stable for selection and context menus. Scrolling
    // should only lay out visible rows, even for a filtered 10,000-object schema.
    fn update_object_filter(&mut self) -> bool {
        let filter = self.filter.trim();
        if self.applied_filter.as_deref() == Some(filter) {
            return false;
        }
        let needle = filter.to_uppercase();
        self.visible_objects = self
            .objects
            .iter()
            .enumerate()
            .filter_map(|(index, object)| {
                (needle.is_empty() || object.name.to_uppercase().contains(&needle)).then_some(index)
            })
            .collect();
        self.applied_filter = Some(filter.to_owned());
        true
    }

    pub(super) fn clear_connection(&mut self) {
        self.replace_objects(Vec::new());
        self.schemas.clear();
        self.schema.clear();
        self.details = None;
        self.column_order = None;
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
    pub(super) history: Vec<crate::workspace::HistoryItem>,
    pub tab: ResultTab,
    pinned: bool,
    pub plan: Option<Grid>,
    pub(super) plan_tree: Option<super::plan::PlanTree>,
    pub(super) statistics: super::statistics::Statistics,
    output: Vec<(Option<usize>, String)>,
    grids: Vec<ResultGrid>,
    active: usize,
    tab_focus: Option<Id>,
    pivot: bool,
    query_grid: GridState,
    pending_output: Option<OutputRequest>,
    focus_output_format: bool,
    bind_name: String,
    bind_value: String,
    bind_kind: BindType,
    bind_null: bool,
}

struct ResultGrid {
    grid: Arc<Grid>,
    query: Option<String>,
    filling: Option<u64>,
    first_rows: Option<Duration>,
    page_ready: Option<Duration>,
}

pub(super) struct LobAction(LobActionKind);

enum LobActionKind {
    Preview {
        id: u64,
        title: String,
        value: Option<String>,
    },
    Output(Box<GridTransfer>),
    Print {
        index: usize,
        mode: PrintMode,
    },
}

impl LobAction {
    pub(super) fn print(index: usize, mode: PrintMode) -> Self {
        Self(LobActionKind::Print { index, mode })
    }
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

    pub(super) fn grid_focus_target(&self) -> Option<Id> {
        (self.tab == ResultTab::Query && !self.grids.is_empty())
            .then(|| self.query_grid.focus_target())
            .flatten()
    }

    pub(super) fn focus_target(&self) -> Option<Id> {
        self.grid_focus_target().or(self.tab_focus)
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
            .print_table(GridView::new(&grid.grid, self.pivot), selection)
    }

    pub(super) fn retain_cursors(&mut self, active: &[u64]) {
        for result in &mut self.grids {
            let grid = &mut result.grid;
            if grid.more.is_some_and(|cursor| !active.contains(&cursor)) {
                Arc::make_mut(grid).more = None;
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
        self.auto_tab(ResultTab::Output);
    }

    pub(super) fn push_output(&mut self, line: Option<usize>, text: String) {
        if self.output.len() >= 500 {
            self.output.remove(0);
        }
        self.output.push((line, text));
    }

    pub(super) fn add_grid(&mut self, mut grid: Grid, fetch: Option<usize>, query: Option<String>) {
        if let Some(index) = fetch
            && let Some(existing) = self.grids.get_mut(index)
        {
            let existing = Arc::make_mut(&mut existing.grid);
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
            self.grids.push(ResultGrid {
                grid: Arc::new(grid),
                query,
                filling: None,
                first_rows: None,
                page_ready: None,
            });
            self.active = self.grids.len() - 1;
            self.query_grid.reset_view();
            self.pending_output = None;
        }
        self.auto_tab(ResultTab::Query);
    }

    pub(super) fn start_query(
        &mut self,
        grid: Grid,
        query: String,
        filling: bool,
        elapsed: Option<Duration>,
    ) {
        let cursor = filling.then_some(grid.more).flatten();
        self.add_grid(grid, None, Some(query));
        let result = &mut self.grids[self.active];
        result.filling = cursor;
        result.first_rows = elapsed;
        result.page_ready = if cursor.is_none() { elapsed } else { None };
    }

    pub(super) fn finish_query_page(
        &mut self,
        cursor: u64,
        mut grid: Grid,
        elapsed: Option<Duration>,
    ) {
        let Some(index) = self
            .grids
            .iter()
            .position(|result| result.filling == Some(cursor))
        else {
            return;
        };
        let result = &mut self.grids[index];
        result.filling = None;
        result.page_ready = elapsed;
        let existing = Arc::make_mut(&mut result.grid);
        existing.rows.append(&mut grid.rows);
        existing.more = grid.more;
        if self.active == index {
            self.query_grid.rows_appended(&result.grid, self.pivot);
        }
    }

    pub(super) fn interrupt_query_page(&mut self) {
        if let Some(result) = self
            .grids
            .iter_mut()
            .find(|result| result.filling.is_some())
        {
            result.filling = None;
            Arc::make_mut(&mut result.grid).more = None;
        }
    }

    pub(super) fn print_lobs(&self) -> (usize, Vec<u64>) {
        let ids = self
            .grids
            .get(self.active)
            .into_iter()
            .flat_map(|result| {
                result
                    .grid
                    .rows
                    .iter()
                    .flatten()
                    .filter_map(|cell| match cell {
                        Cell::DeferredLob(lob) if lob.preview().is_none() => Some(lob.id()),
                        _ => None,
                    })
            })
            .collect();
        (self.active, ids)
    }

    fn apply_lob_previews(&mut self, cells: Vec<(u64, Cell)>) {
        let mut remaining: std::collections::HashMap<_, _> = cells.into_iter().collect();
        for cell in self
            .grids
            .iter_mut()
            .flat_map(|result| Arc::make_mut(&mut result.grid).rows.iter_mut().flatten())
        {
            if remaining.is_empty() {
                break;
            }
            if let Cell::DeferredLob(id) = cell
                && let Some(loaded) = remaining.remove(&id.id())
            {
                match loaded {
                    Cell::Preview(text) => id.cache_preview(text),
                    complete => *cell = complete,
                }
            }
        }
    }

    pub(super) fn lob_values_loaded(&mut self) {
        if let Some(result) = self.grids.get(self.active) {
            self.query_grid
                .values_loaded(GridView::new(&result.grid, self.pivot));
        }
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
            self.present_side_tab(SideTab::Objects);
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

    // An identifier under the worksheet caret can refer to an entirely
    // different object. Only a focused, selected row takes priority for F12.
    fn focused_list_object(&self, context: &egui::Context) -> Option<&ObjectRef> {
        let (id, index) = self.browser.focused_object?;
        if self.browser.selected.contains(&index) && context.memory(|memory| memory.has_focus(id)) {
            self.browser.objects.get(index)
        } else {
            None
        }
    }

    pub(super) fn object_at_cursor(&mut self, command: super::Action, context: &egui::Context) {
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
        if matches!(command, super::Action::FindObject)
            && let Some(object) = self.focused_list_object(context).cloned()
        {
            self.open_object(command, object);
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

    fn side_tab_content(&mut self, ui: &mut Ui, tab: SideTab) {
        super::theme::sidebar_spacing(ui);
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
        let filter_id = egui::Id::unique("object-list-filter");
        let mut refresh = false;
        let mut schemas = false;
        bar_frame(ui, 4, 3).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Schema");
                let refresh_width = ui
                    .painter()
                    .layout_no_wrap(
                        "Refresh".into(),
                        egui::TextStyle::Button.resolve(ui.style()),
                        ui.visuals().text_color(),
                    )
                    .size()
                    .x
                    + 2.0 * ui.spacing().button_padding.x;
                let field_width = ui.available_width()
                    - refresh_width
                    - 22.0
                    - 2.0 * ui.spacing().item_spacing.x
                    - ui.spacing().button_padding.x * 2.0;
                let schema = ui.add(
                    egui::TextEdit::singleline(&mut self.browser.schema).desired_width(field_width),
                );
                if schema.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && ready {
                    refresh = true;
                }
                if ui
                    .add_enabled(ready, egui::Button::new("…").min_size(vec2(22.0, 0.0)))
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
                    .width(ui.available_width())
                    .truncate()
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
                .width(ui.available_width())
                .truncate()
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
                    .id(filter_id)
                    .hint_text("Filter objects…")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.browser.focus_object_filter) {
                filter.request_focus();
            }
            if filter.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && ready {
                refresh = true;
            }
        });
        if schemas {
            self.submit(Task::Schemas, "Loading schemas");
        }
        if std::mem::take(&mut refresh) {
            self.refresh_objects();
        }
        if !connected {
            empty(ui, "Connect to browse Oracle objects.");
            return;
        }
        if self.browser.objects.is_empty() {
            empty(ui, "Use Refresh to load objects for this schema.");
            return;
        }

        let reset_scroll = self.browser.update_object_filter();
        let visible = Arc::clone(&self.browser.visible_objects);
        if visible.is_empty() {
            empty(ui, "No matching objects.");
            return;
        }
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.spacing_mut().button_padding = vec2(4.0, 1.0);
        let row_height = list_row_height(ui);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("objects")
            .auto_shrink([false; 2]);
        if reset_scroll {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, row_height, visible.len(), |ui, rows| {
            for &index in &visible[rows] {
                let object = self.browser.objects[index].clone();
                ui.push_id((&object.owner, &object.kind, &object.name), |ui| {
                    let text = if object.status == "INVALID" {
                        format!("{} [invalid]", object.name)
                    } else {
                        object.name.clone()
                    };
                    let selected = self.browser.selected.contains(&index);
                    let icon = self.icons.object(&object.kind, ui.visuals().dark_mode);
                    let response = super::theme::list_button(
                        ui,
                        icon,
                        &text,
                        selected,
                        vec2(ui.available_width(), row_height),
                    );
                    if response.has_focus() || response.clicked() {
                        self.browser.focused_object = Some((response.id, index));
                    }
                    if response.clicked() {
                        if !ui.input(|i| i.modifiers.command || i.modifiers.shift) {
                            self.browser.selected.clear();
                            self.browser.selected.insert(index);
                        } else if !self.browser.selected.remove(&index) {
                            self.browser.selected.insert(index);
                        }
                    }
                    if response.double_clicked() {
                        action = Some(ObjectAction::Describe(object.clone(), SideTab::Properties));
                    }
                    response
                        .on_hover_text(format!(
                            "{} {} • {}",
                            object.kind,
                            object.identifier(),
                            object.status
                        ))
                        .context_menu(|ui| {
                            if ui
                                .add_enabled(ready, egui::Button::new("Refresh"))
                                .clicked()
                            {
                                refresh = true;
                                ui.close();
                            }
                            ui.separator();
                            if object.has_rows() {
                                for (title, command, count) in [
                                    ("Query", super::Action::QuickQuery, false),
                                    ("Count Query", super::Action::QuickCount, true),
                                ] {
                                    if self.action_button(ui, title, command).clicked() {
                                        action = Some(ObjectAction::Query(object.clone(), count));
                                        ui.close();
                                    }
                                }
                                ui.separator();
                            }
                            if ui.button("Show in Object Viewer").clicked() {
                                action =
                                    Some(ObjectAction::Describe(object.clone(), SideTab::Viewer));
                                ui.close();
                            }
                            if ui.button("Properties").clicked() {
                                action = Some(ObjectAction::Describe(
                                    object.clone(),
                                    SideTab::Properties,
                                ));
                                ui.close();
                            }
                            if ui.button("Load DDL").clicked() {
                                action = Some(ObjectAction::Ddl(object.clone()));
                                ui.close();
                            }
                            ui.separator();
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
                                        action =
                                            Some(ObjectAction::Manage(operation, targets.clone()));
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
                            ui.separator();
                            if ui.button("Copy").clicked() {
                                let identifiers: Vec<_> =
                                    targets.iter().map(ObjectRef::identifier).collect();
                                ui.ctx().copy_text(identifiers.join("\n"));
                                ui.close();
                            }
                            if ui.button("Select All").clicked() {
                                self.browser.selected = visible.iter().copied().collect();
                                ui.close();
                            }
                            if ui.button("Filter…").clicked() {
                                ui.memory_mut(|memory| memory.request_focus(filter_id));
                                ui.close();
                            }
                        });
                });
            }
        });
        if refresh && self.job.is_none() {
            self.refresh_objects();
        }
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

    fn insert_column(&mut self, name: &str) {
        let doc = self.document_mut();
        let source = &mut doc.sheet.text;
        let selection = crate::script::char_to_byte(source, doc.editor.selection.start)
            ..crate::script::char_to_byte(source, doc.editor.selection.end);
        let text = object_tree::column_insertion(name, source, selection.clone());
        let end = selection.start + text.len();
        source.replace_range(selection, &text);
        doc.editor.select_bytes(source, end..end);
        doc.sheet.modified = true;
        self.dirty_snapshot = true;
    }

    fn object_properties(&mut self, ui: &mut Ui) {
        let Some(details) = &self.browser.details else {
            empty(ui, "Choose an object from the Object List.");
            return;
        };
        let mut show_viewer = false;
        bar_frame(ui, 4, 3).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(details.object.identifier())
                        .strong()
                        .monospace(),
                )
                .truncate()
                .selectable(true),
            );
            show_viewer = ui.small_button("Object Viewer").clicked();
        });
        if show_viewer {
            self.present_side_tab(SideTab::Viewer);
            return;
        }
        if details.properties.is_empty() {
            empty(ui, "No dictionary properties are visible for this object.");
            return;
        }
        let row_height = ui.spacing().interact_size.y;
        ui.spacing_mut().item_spacing.y = 1.0;
        egui::ScrollArea::vertical()
            .id_salt((
                "oracle-object-properties",
                &details.object.owner,
                &details.object.name,
                &details.object.kind,
            ))
            .auto_shrink([false; 2])
            .show_rows(ui, row_height, details.properties.len(), |ui, rows| {
                for (name, value) in &details.properties[rows] {
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        let label_width = (ui.available_width() * 0.45).min(145.0);
                        ui.add_sized([label_width, row_height], egui::Label::new(name).truncate())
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
            empty(ui, "Choose an object from the Object List.");
            return;
        };
        let mut action = None;
        let mut show_properties = false;
        bar_frame(ui, 4, 3).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(details.object.identifier())
                        .monospace()
                        .strong(),
                )
                .truncate()
                .selectable(true),
            );
            ui.label(RichText::new(&details.object.kind).small());
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Load DDL").clicked() {
                    action = Some(ObjectAction::Ddl(details.object.clone()));
                }
                if details.object.has_rows() && ui.small_button("Query").clicked() {
                    action = Some(ObjectAction::Query(details.object.clone(), false));
                }
                show_properties = ui.small_button("Properties").clicked();
                if self.browser.details_tab == ObjectPage::Tree
                    && let Some(columns) =
                        details.sections.iter().find(|grid| grid.title == "Columns")
                    && ui
                        .selectable_label(self.browser.column_order.is_some(), "A–Z")
                        .on_hover_text("Sort columns alphabetically or restore table order")
                        .clicked()
                {
                    self.browser.column_order = self
                        .browser
                        .column_order
                        .is_none()
                        .then(|| object_tree::alphabetical_order(columns));
                }
            });
            egui::ComboBox::from_id_salt("object-section")
                .width(ui.available_width())
                .truncate()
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
        if show_properties {
            self.present_side_tab(SideTab::Properties);
            return;
        }
        let mut selected = Selection::default();
        match self.browser.details_tab {
            ObjectPage::Tree => match object_tree::show(
                ui,
                &self.icons,
                details,
                self.browser.column_order.as_deref(),
            ) {
                Some(object_tree::TreeAction::Insert(text)) => {
                    action = Some(ObjectAction::Insert(text))
                }
                Some(object_tree::TreeAction::Column(name)) => self.insert_column(&name),
                Some(object_tree::TreeAction::Section(index)) => {
                    self.browser.details_tab = ObjectPage::Section(index)
                }
                None => {}
            },
            ObjectPage::Section(index) => {
                if let Some(grid) = details.sections.get(index)
                    && let Some(view) = show_grid(
                        ui,
                        "object-detail",
                        grid,
                        false,
                        &mut selected,
                        Default::default(),
                    )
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
        self.browser
            .outline
            .show(ui, &mut self.documents[self.active]);
    }

    pub(super) fn result_panel(&mut self, ui: &mut Ui) {
        super::theme::panel_scrollbars(ui);
        ui.set_min_height(ui.available_height());
        let document_id = self.document().id;
        let mut show_tools_below = true;
        bar_frame(ui, 5, 4).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                super::theme::result_bar_style(ui);
                self.result_pin(ui);
                for tab in ResultTab::ALL {
                    let button = if let Some(image) = tab.icon().and_then(|index| {
                        self.icons
                            .image(Toolbar::Results, index, ui.visuals().dark_mode)
                    }) {
                        egui::Button::image_and_text(image, tab.title())
                            .selected(self.document().results.tab == tab)
                    } else {
                        egui::Button::selectable(self.document().results.tab == tab, tab.title())
                    };
                    let response = ui.add(button);
                    if response.clicked() {
                        self.document_mut().results.tab = tab;
                    }
                    if self.document().results.tab == tab {
                        self.document_mut().results.tab_focus = Some(response.id);
                    }
                    if response.hovered()
                        && let Some(key) =
                            self.shortcut_label(ui.ctx(), super::Action::ShowResults(tab))
                    {
                        response.on_hover_text(key.as_ref());
                    }
                    if tab == ResultTab::Plan {
                        self.plan_view_menu(ui);
                    }
                }
                if ui.available_size_before_wrap().x >= 350.0 {
                    self.grid_toolbar(ui);
                    show_tools_below = false;
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Hide results").clicked() {
                        self.show_results = false;
                    }
                });
            });
        });
        ui.push_id(document_id, |ui| {
            let tab = self.document().results.tab;
            let style = match tab {
                ResultTab::Statistics => Some(1),
                ResultTab::Output => Some(2),
                ResultTab::History => Some(3),
                ResultTab::Binds => Some(4),
                _ => None,
            };
            if let Some(i) = style {
                self.preferences.settings.grid.appearance[i].apply(ui);
            }
            match tab {
                ResultTab::Query => self.query_panel(ui, show_tools_below),
                ResultTab::Output => self.output_panel(ui),
                ResultTab::Statistics => self.statistics_panel(ui),
                ResultTab::Plan => self.plan_panel(ui),
                ResultTab::History => self.history_panel(ui),
                ResultTab::Binds => self.bind_panel(ui),
                ResultTab::Find => self.file_search_panel(ui),
            }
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
                if let Some(view) = show_grid(
                    ui,
                    "statistics",
                    statistics,
                    false,
                    &mut selection,
                    self.preferences.settings.grid.appearance[1],
                ) {
                    self.cell_view = Some(view);
                }
            }
        } else {
            empty(ui, "Enable Session Statistics and execute a statement.");
        }
    }

    fn plan_panel(&mut self, ui: &mut Ui) {
        let mut text = self.preferences.settings.plan_text;
        if self.document().results.plan_tree.is_some() {
            let has_plan = self.document().results.plan.is_some();
            ui.horizontal(|ui| {
                ui.selectable_value(&mut text, false, "Tree");
                ui.add_enabled_ui(has_plan, |ui| {
                    ui.selectable_value(&mut text, true, "Text");
                });
                if !text && let Some(tree) = &mut self.documents[self.active].results.plan_tree {
                    ui.checkbox(&mut tree.show_details, "Details");
                }
            });
            self.save_plan_view(text);
        }
        let results = &mut self.documents[self.active].results;
        if let Some(tree) = &mut results.plan_tree
            && (!text || results.plan.is_none())
        {
            tree.show(ui);
            return;
        }
        if let Some(plan) = &results.plan {
            let mut selection = Selection::default();
            if let Some(view) =
                show_grid(ui, "plan", plan, false, &mut selection, Default::default())
            {
                self.cell_view = Some(view);
            }
        } else {
            empty(ui, "Run Explain Plan (F9) to display the execution plan.");
        }
    }

    fn query_panel(&mut self, ui: &mut Ui, show_tools: bool) {
        self.documents[self.active]
            .results
            .query_grid
            .configure(&self.preferences.settings.grid);
        let job_active = self.job.is_some();
        let connected = self.session.connection.is_some();
        let settings = self.grid_output_options();
        let mut fetch = None;
        let mut event = None;
        bar_frame(ui, 5, 2).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if show_tools {
                    self.grid_toolbar(ui);
                }
                let results = &mut self.documents[self.active].results;
                if results.grids.is_empty() {
                    ui.label("No records");
                    return;
                }
                if results.grids.len() > 1 {
                    egui::ComboBox::from_id_salt("result-set")
                        .selected_text(format!("Result {}", results.active + 1))
                        .show_ui(ui, |ui| {
                            for index in 0..results.grids.len() {
                                if ui
                                    .selectable_value(
                                        &mut results.active,
                                        index,
                                        format!(
                                            "{} {}",
                                            index + 1,
                                            results.grids[index].grid.title
                                        ),
                                    )
                                    .changed()
                                {
                                    results.query_grid.reset_view();
                                    results.pending_output = None;
                                }
                            }
                        });
                }
                let result = &results.grids[results.active];
                let grid = &result.grid;
                result.show_status(ui, results.query_grid.current_record(results.pivot));
                if let Some(cursor) = grid.more
                    && ui
                        .add_enabled(!job_active && connected, egui::Button::new("Fetch More"))
                        .clicked()
                {
                    fetch = Some((results.active, cursor));
                }
                ui.checkbox(&mut results.query_grid.show_value, "Value")
                    .on_hover_text("Show the current cell beside the grid");
                let view = GridView::new(grid, results.pivot);
                if ui.small_button("Find…").clicked() {
                    results.query_grid.open_search();
                }
                if ui.small_button("Copy As…").clicked() {
                    event = Some(GridEvent::Output(
                        results.query_grid.copy_as(view, settings).into(),
                    ));
                }
                for (label, operation) in [("Copy", Transfer::Copy), ("Export…", Transfer::Export)]
                {
                    if ui
                        .small_button(label)
                        .on_hover_text("Hold Shift to choose a format for this action")
                        .clicked()
                    {
                        event = Some(GridEvent::Output(
                            results
                                .query_grid
                                .request(
                                    view,
                                    operation,
                                    settings.format,
                                    settings.headers,
                                    false,
                                    ui.input(|input| input.modifiers.shift),
                                )
                                .into(),
                        ));
                    }
                }
            });
        });
        let results = &mut self.documents[self.active].results;
        if results.grids.is_empty() {
            empty(ui, "Execute a query (F10) to show rows here.");
            return;
        }
        let view = GridView::new(&results.grids[results.active].grid, results.pivot);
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
                GridEvent::FormatOptions => self.grid_settings_open = true,
                GridEvent::Cell(title, value) => self.cell_view = Some((title, value)),
                GridEvent::InsertColumn(name) => self.insert_column(&name),
                GridEvent::DeferredCell(title, id) => self.load_lob_previews(
                    vec![id],
                    LobAction(LobActionKind::Preview {
                        id,
                        title,
                        value: None,
                    }),
                ),
                GridEvent::Output(request) => self.perform_grid_output(ui.ctx(), *request),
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

    pub(super) fn grid_copy_as_shortcut(&mut self, context: &egui::Context) -> bool {
        let results = &self.document().results;
        if !self.show_results || !results.has_grid_focus(context) {
            return false;
        }
        let pressed = context.input_mut(|input| {
            [egui::Modifiers::COMMAND, egui::Modifiers::CTRL]
                .into_iter()
                .any(|modifier| {
                    super::editor::consume_exact_key(
                        input,
                        modifier | egui::Modifiers::SHIFT,
                        egui::Key::C,
                    )
                })
        });
        if pressed && let Some(grid) = results.grids.get(results.active) {
            let request = results.query_grid.copy_as(
                GridView::new(&grid.grid, results.pivot),
                self.grid_output_options(),
            );
            self.perform_grid_output(context, request);
            return true;
        }
        false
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
        if results.size_menu(ui) {
            self.show_results = true;
        }
        ui.separator();
        let empty = Grid {
            title: String::new(),
            columns: Vec::new(),
            rows: Vec::new(),
            more: None,
        };
        let grid = results.grids.get(results.active);
        let view = GridView::new(grid.map_or(&empty, |r| r.grid.as_ref()), results.pivot);
        let request = ui
            .add_enabled_ui(grid.is_some(), |ui| {
                query_grid::output_menu(ui, view, &results.query_grid, options)
            })
            .inner;
        ui.separator();
        ui.menu_button("Format Options", |ui| {
            grid_options(ui, &mut options);
            if ui.button("Grid Settings…").clicked() {
                self.grid_settings_open = true;
                ui.close();
            }
        });
        ui.separator();
        ui.add_enabled_ui(grid.is_some(), |ui| {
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
        });
        if results.navigation_menu(ui) {
            self.show_results = true;
        }
        ui.separator();
        self.print_menu(ui, super::PrintTarget::Grid);
        self.save_grid_options(options, false);
        if let Some(request) = request {
            self.perform_grid_output(ui.ctx(), request);
        }
    }

    fn save_grid_options(&mut self, options: OutputOptions, changed: bool) {
        if changed
            || options.format != self.preferences.settings.grid_output_format
            || options.headers != self.preferences.settings.grid_output_headers
        {
            self.preferences.settings.grid_output_format = options.format;
            self.preferences.settings.grid_output_headers = options.headers;
            self.persist_preferences();
        }
    }

    fn grid_output_options(&self) -> OutputOptions {
        OutputOptions {
            format: self.preferences.settings.grid_output_format,
            headers: self.preferences.settings.grid_output_headers,
        }
    }

    fn perform_grid_output(&mut self, context: &egui::Context, mut request: OutputRequest) {
        request.options = self.preferences.settings.grid.export.clone();
        if matches!(request.operation, Transfer::Preview) {
            // Use the system CSV dialect even when the user exports delimited text with a custom separator.
            request.options = crate::oracle::ExportOptions {
                lowercase: request.options.lowercase,
                ..Default::default()
            };
        }
        if std::mem::take(&mut request.choose_format) {
            let results = &mut self.documents[self.active].results;
            if let Some(query) = results
                .grids
                .get(results.active)
                .and_then(|result| result.query.as_deref())
            {
                request.table = object_reference::query_table(query).unwrap_or_default();
            }
            self.dialog_return_focus = results.focus_target();
            results.focus_output_format = true;
            results.pending_output = Some(request);
            results.tab = ResultTab::Query;
            self.show_results = true;
            return;
        }
        if self.grid_transfer.is_some()
            || self.job.as_ref().is_some_and(|job| {
                matches!(job.lob_action, Some(LobAction(LobActionKind::Output(_))))
            })
        {
            self.notice("A result transfer is already running.");
            return;
        }
        let open_after = matches!(
            request.operation,
            Transfer::ExportAndOpen | Transfer::Preview
        );
        if matches!(request.operation, Transfer::Preview) {
            match self.viewer_path(request.format) {
                Ok(path) => request.path = Some(path),
                Err(error) => {
                    self.notice(format!("Cannot create a temporary viewer file. {error}"));
                    return;
                }
            }
            request.explicit_options = true;
        }
        let results = &self.documents[self.active].results;
        let Some(grid) = results.grids.get(results.active) else {
            return;
        };
        if matches!(
            request.operation,
            Transfer::Export | Transfer::ExportAndOpen
        ) && request.path.is_none()
        {
            let ext = request.format.extension();
            let Some(path) = rfd::FileDialog::new()
                .add_filter(request.format.label(), &[ext])
                .set_file_name(grid_settings::filename(
                    &self.preferences.settings.grid.filename,
                    self.document().name(),
                    self.export_number,
                    ext,
                ))
                .save_file()
            else {
                return;
            };
            self.export_number = self.export_number.saturating_add(1);
            request.path = Some(path);
        }
        if open_after
            && let Some(path) = &request.path
            && let Err(error) = viewer::check_destination(path, request.format)
        {
            self.notice(error.to_string());
            return;
        }
        if matches!(request.format, GridFormat::Csv | GridFormat::Json)
            && let Some(path) = request.path.take()
        {
            let export = request.file_export(path, grid.grid.clone(), grid.query.as_deref());
            let task = if open_after {
                Task::ExportGridForViewer(Box::new(export))
            } else {
                Task::ExportGrid(Box::new(export))
            };
            self.submit(task, "Exporting results");
            return;
        }
        let transfer = GridTransfer::new(request, grid.grid.clone(), grid.query.clone());
        self.start_grid_transfer(context, transfer, true);
    }

    pub(super) fn load_lob_previews(&mut self, ids: Vec<u64>, action: LobAction) {
        let task = match &action.0 {
            LobActionKind::Output(_) => Task::ReadLobValues(ids),
            _ => Task::ReadLobPreviews(ids),
        };
        if self.submit(task, "Loading large values")
            && let Some(job) = &mut self.job
        {
            job.lob_action = Some(action);
        }
    }

    pub(super) fn apply_lob_previews(&mut self, source: Option<usize>, values: Vec<(u64, Cell)>) {
        match self.job.as_mut().and_then(|job| job.lob_action.as_mut()) {
            Some(LobAction(LobActionKind::Output(transfer))) => {
                transfer.add_lob_values(values);
                return;
            }
            Some(LobAction(LobActionKind::Preview { id, value, .. })) => {
                *value = values
                    .iter()
                    .find(|(key, _)| key == id)
                    .map(|(_, cell)| cell.text().to_owned());
            }
            _ => {}
        }
        if let Some(source) = source {
            self.documents[source].results.apply_lob_previews(values);
        }
    }

    pub(super) fn finish_lob_action(
        &mut self,
        context: &egui::Context,
        source: Option<usize>,
        action: LobAction,
    ) {
        if let LobActionKind::Output(transfer) = action.0 {
            self.start_grid_transfer(context, *transfer, false);
            return;
        }
        let Some(source) = source else {
            return;
        };
        self.documents[source].results.lob_values_loaded();
        if source != self.active {
            self.notice("Large values are loaded in the original worksheet.");
            return;
        }
        let active = self.document().results.active;
        match action.0 {
            LobActionKind::Preview {
                title,
                value: Some(value),
                ..
            } => self.cell_view = Some((title, value)),
            LobActionKind::Print { index, mode } if index == active => {
                self.open_print_dialog(context, super::PrintTarget::Grid, mode)
            }
            _ => self.notice("Large values are loaded in the original result."),
        }
    }

    fn grid_output_dialog(&mut self, context: &egui::Context) {
        let results = &mut self.documents[self.active].results;
        let Some(mut request) = results.pending_output.take() else {
            return;
        };
        let has_query = results
            .grids
            .get(results.active)
            .is_some_and(|result| result.query.is_some());
        let mut options = OutputOptions {
            format: request.format,
            headers: request.headers,
        };
        let mut accept = false;
        let mut cancel = false;
        let modal = egui::Modal::new(Id::unique("query-grid-output")).show(context, |ui| {
            ui.heading(request.operation.label());
            let format = grid_options(ui, &mut options);
            if std::mem::take(&mut results.focus_output_format) {
                format.request_focus();
            }
            ui.add_enabled_ui(has_query, |ui| {
                ui.checkbox(&mut request.include_query, "Include Query");
            });
            ui.checkbox(&mut request.include_table, "Include Table Name");
            if request.include_table {
                ui.horizontal(|ui| {
                    let label = ui.label("Table Name");
                    ui.text_edit_singleline(&mut request.table)
                        .labelled_by(label.id);
                });
            }
            let valid_table = !request.include_table
                || if options.format == GridFormat::SqlInserts {
                    object_reference::qualified_table(&request.table)
                } else {
                    !request.table.trim().is_empty()
                };
            ui.horizontal(|ui| {
                accept = ui
                    .add_enabled(valid_table, egui::Button::new(request.operation.label()))
                    .clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        request.format = options.format;
        request.headers = options.headers;
        if accept {
            request.explicit_options = true;
            self.perform_grid_output(context, request);
        } else if !cancel && !modal.should_close() {
            self.documents[self.active].results.pending_output = Some(request);
        }
    }

    fn output_panel(&mut self, ui: &mut Ui) {
        let face = self.preferences.settings.grid.appearance[2];
        let mut goto = None;
        let mut open_output = None;
        let results = &self.document().results;
        if results.output.is_empty() {
            empty(ui, "Messages from the current worksheet appear here.");
        }
        egui::ScrollArea::both()
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for (line, message) in &results.output {
                    let response = if let Some(line) = line {
                        let response = ui.link(
                            face.panel_text(RichText::new(format!("Line {line}: {message}"))),
                        );
                        if response.clicked() {
                            goto = Some(*line);
                        }
                        response
                    } else {
                        ui.add(
                            egui::Label::new(face.panel_text(RichText::new(message).monospace()))
                                .selectable(true),
                        )
                    };
                    response.context_menu(|ui| {
                        if ui.button("Copy").clicked() {
                            ui.ctx().copy_text(output_entry(*line, message));
                            ui.close();
                        }
                        if ui.button("Copy Text Column").clicked() {
                            ui.ctx().copy_text(collect_output(&results.output, false));
                            ui.close();
                        }
                        if ui.button("Copy All").clicked() {
                            ui.ctx().copy_text(collect_output(&results.output, true));
                            ui.close();
                        }
                        ui.separator();
                        for (label, with_lines) in [
                            ("Open Text Column in Editor", false),
                            ("Open All in Editor", true),
                        ] {
                            if ui.button(label).clicked() {
                                open_output = Some(collect_output(&results.output, with_lines));
                                ui.close();
                            }
                        }
                    });
                }
            });
        if goto.is_some() {
            self.document_mut().editor.goto = goto;
        }
        if let Some(output) = open_output {
            self.new_document(output, Some("Output".into()));
        }
    }

    fn history_panel(&mut self, ui: &mut Ui) {
        let face = self.preferences.settings.grid.appearance[3];
        let mut selected = None;
        let mut clear = false;
        let options = &self.preferences.settings.grid.history;
        let history = if options.global {
            &mut self.preferences.history
        } else {
            &mut self.documents[self.active].results.history
        };
        ui.horizontal(|ui| {
            clear = ui.small_button("Clear History").clicked();
            ui.label(format!("{} statements", history.len()));
        });
        let row_height = list_row_height(ui);
        egui::ScrollArea::vertical().show_rows(ui, row_height, history.len(), |ui, rows| {
            for row in rows {
                let item = &history[history.len() - 1 - row];
                let end = item.sql.floor_char_boundary(item.sql.len().min(1024));
                let sql = item.sql[..end].lines().next().unwrap_or_default();
                let text = face.panel_text(RichText::new(format!("{}   {sql}", item.time)));
                let button = egui::Button::selectable(false, text)
                    .min_size(vec2(0.0, row_height))
                    .truncate();
                if ui
                    .add(button)
                    .on_hover_ui(|ui| {
                        ui.label(&item.summary);
                        ui.label(&item.sql);
                    })
                    .double_clicked()
                {
                    selected = Some(item.sql.clone());
                }
            }
        });
        if clear {
            history.clear();
            self.persist_preferences();
        }
        if let Some(sql) = selected {
            use crate::workspace::grid::HistoryAction;
            let options = &self.preferences.settings.grid.history;
            match options.action {
                HistoryAction::Worksheet => self.new_document(sql, Some("History".into())),
                HistoryAction::Copy => ui.ctx().copy_text(sql),
                action => {
                    let select = options.select;
                    let doc = self.document_mut();
                    let range = if action == HistoryAction::Replace {
                        0..doc.sheet.text.len()
                    } else {
                        super::editor::stream_selection(&doc.sheet.text, &doc.editor.selection)
                    };
                    let end = range.start + sql.len();
                    super::editor::replace_range(doc, range, &sql);
                    if !select {
                        doc.editor.select_bytes(&doc.sheet.text, end..end);
                    }
                    self.dirty_snapshot = true;
                }
            }
        }
    }

    fn bind_panel(&mut self, ui: &mut Ui) {
        let face = self.preferences.settings.grid.appearance[4];
        let results = &mut self.documents[self.active].results;
        let mut new = None;
        let mut parse = false;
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
            parse = ui
                .add_enabled(self.job.is_none(), egui::Button::new("Parse Binds"))
                .on_hover_text(
                    "Add missing variables from the current statement as NULL text values",
                )
                .clicked();
        });
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (name, bind) in &self.binds {
                let label = bind_variables::editable_name(name);
                if ui
                    .selectable_label(
                        false,
                        face.panel_text(RichText::new(format!(
                            ":{label}   {:?}   {}",
                            bind.kind,
                            bind.text.as_deref().unwrap_or("NULL")
                        ))),
                    )
                    .clicked()
                {
                    results.bind_name = label.into_owned();
                    results.bind_kind = bind.kind;
                    results.bind_null = bind.text.is_none();
                    results.bind_value = bind.text.clone().unwrap_or_default();
                }
            }
        });
        if parse {
            self.parse_binds();
        } else if let Some((name, value)) = new {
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

fn output_entry(line: Option<usize>, message: &str) -> String {
    match line {
        Some(line) => format!("Line {line}: {message}"),
        None => message.to_owned(),
    }
}

fn collect_output(output: &[(Option<usize>, String)], with_lines: bool) -> String {
    use std::fmt::Write;

    let mut text = String::new();
    for (index, (line, message)) in output.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        if with_lines && let Some(line) = line {
            let _ = write!(text, "Line {line}: ");
        }
        text.push_str(message);
    }
    text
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

fn list_row_height(ui: &Ui) -> f32 {
    // show_rows must reserve the full icon height, including padding, even
    // when the font is smaller. Otherwise the last row scrolls out of reach.
    let content = ui
        .text_style_height(&egui::TextStyle::Button)
        .max(super::theme::LIST_ICON_SIZE);
    let button_height = content + 2.0 * ui.spacing().button_padding.y;
    ui.spacing().interact_size.y.max(button_height.ceil())
}

fn empty(ui: &mut Ui, message: &str) {
    egui::Frame::new().inner_margin(8).show(ui, |ui| {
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
    face: crate::workspace::grid::Appearance,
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
            let row_height = ui
                .style()
                .override_font_id
                .as_ref()
                .map_or(16.0, |f| (f.size + 5.0).max(16.0));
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
                    body.rows(row_height, row_count, |mut row| {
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
                                let size = vec2(ui.available_width().max(20.0), row_height - 1.0);
                                let (rect, hit) =
                                    ui.allocate_exact_size(size, Sense::click_and_drag());
                                let selected = selection.contains(r, c);
                                let classic_selection = selected && !ui.visuals().dark_mode;
                                if selected {
                                    let fill = if classic_selection {
                                        super::theme::HIGHLIGHT
                                    } else {
                                        ui.visuals().selection.bg_fill
                                    };
                                    ui.painter().rect_filled(rect, 0.0, fill);
                                }
                                let color = if classic_selection {
                                    Color32::WHITE
                                } else if matches!(cell, Cell::Null) {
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
                                if face.italic || face.underline {
                                    let galley = egui::WidgetText::from(face.text(label, color))
                                        .into_galley(
                                            ui,
                                            Some(egui::TextWrapMode::Truncate),
                                            rect.width(),
                                            egui::TextStyle::Body,
                                        );
                                    ui.painter().galley(
                                        align.anchor_size(pos, galley.size()).min,
                                        galley,
                                        color,
                                    );
                                } else {
                                    ui.painter().text(
                                        pos,
                                        align,
                                        label,
                                        ui.style()
                                            .override_font_id
                                            .clone()
                                            .unwrap_or_else(grid_font),
                                        color,
                                    );
                                }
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

fn grid_options(ui: &mut Ui, options: &mut OutputOptions) -> egui::Response {
    let format = egui::ComboBox::from_id_salt("grid-output-format")
        .selected_text(options.format.label())
        .show_ui(ui, |ui| {
            for format in GridFormat::ALL {
                ui.selectable_value(&mut options.format, format, format.label());
            }
        });
    ui.checkbox(&mut options.headers, "Include Column Headers");
    format.response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_scrolls_from_the_latest_entry_to_the_oldest_with_long_lines() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.preferences.history = (0..1000)
            .map(|i| crate::workspace::HistoryItem {
                time: format!("entry-{i:04}"),
                sql: "a".repeat(2000),
                summary: String::new(),
            })
            .collect();
        let mut draw = |scroll| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(400.0, 200.0),
                )),
                events: vec![egui::Event::PointerMoved(egui::pos2(80.0, 90.0))],
                ..Default::default()
            };
            let mut frame = context.run_ui(input, |ui| {
                ui.input_mut(|input| input.smooth_scroll_delta.y = scroll);
                app.history_panel(ui)
            });
            frame.textures_delta.clear();
            frame
                .shapes
                .into_iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = shape.shape
                        && text.galley.text().starts_with("entry-")
                        && shape.clip_rect.intersects(text.visual_bounding_rect())
                    {
                        assert!(text.galley.elided);
                        return Some(text.galley.text()[..10].to_owned());
                    }
                    None
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(draw(0.0).first().unwrap(), "entry-0999");
        draw(-50000.0);
        assert_eq!(draw(0.0).last().unwrap(), "entry-0000");
        draw(50000.0);
        assert_eq!(draw(0.0).first().unwrap(), "entry-0999");
    }

    #[test]
    fn inserting_columns_repeats_the_separator_and_keeps_a_single_caret() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        for (before, after) in [
            ("select a, |b", "select a, ID, \"Café\", b"),
            ("select a|,b", "select a,ID,\"Café\",b"),
            ("select a| ,b", "select a ,ID ,\"Café\" ,b"),
            ("select á|, b", "select á, ID, \"Café\", b"),
        ] {
            let caret = before.find('|').unwrap();
            let doc = app.document_mut();
            doc.sheet.text = before.replace('|', "");
            doc.editor.select_bytes(&doc.sheet.text, caret..caret);
            app.insert_column("ID");
            app.insert_column("Café");
            let doc = app.document();
            assert_eq!(doc.sheet.text, after);
            assert!(doc.editor.selection.is_empty());
            assert!(doc.sheet.modified);
        }
    }

    #[test]
    fn inserting_a_column_respects_qualifiers_and_replaces_only_the_selection() {
        assert_eq!(object_tree::column_insertion("ID", "select t.", 9..9), "ID");
        assert_eq!(
            object_tree::column_insertion("ID", "selectFROM", 6..6),
            " ID "
        );
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let doc = app.document_mut();
        doc.sheet.text = "select t.á, old, name".into();
        let start = doc.sheet.text.find("old").unwrap();
        doc.editor.select_bytes(&doc.sheet.text, start..start + 3);
        app.insert_column("FROM");
        assert_eq!(app.document().sheet.text, "select t.á, \"FROM\", name");
    }

    #[test]
    fn only_the_focused_object_list_selection_takes_priority_for_find_object() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let id = Id::unique("row");
        app.browser.objects = ["EMP", "EMP_ROLE"]
            .map(|name| ObjectRef {
                owner: "SCOTT".into(),
                name: name.into(),
                kind: "TABLE".into(),
                status: "VALID".into(),
            })
            .into();
        app.browser.selected.extend([0, 1]);
        app.browser.focused_object = Some((id, 1));
        context.memory_mut(|memory| memory.request_focus(id));
        assert_eq!(app.focused_list_object(&context).unwrap().name, "EMP_ROLE");
        app.document().focus_editor(&context);
        assert!(app.focused_list_object(&context).is_none());
        app.browser.clear_connection();
        assert!(app.browser.focused_object.is_none());
    }

    #[test]
    fn result_buttons_keep_full_names_and_remain_clickable_when_wrapped() {
        for (width, classic, dark) in [
            (320.0, true, false),
            (610.0, false, true),
            (960.0, true, true),
        ] {
            let context = egui::Context::default();
            let mut app = App::initialize(&context, None, Vec::new());
            app.preferences.settings.classic_layout = classic;
            crate::ui::theme::apply_style(&context, dark);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 280.0));
            let mut draw = |events| {
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                };
                let mut frame = context.run_ui(raw, |ui| app.result_panel(ui));
                frame.textures_delta.clear();
                frame.shapes
            };
            let shapes = draw(Vec::new());
            let locate = |title: &str| {
                shapes
                    .iter()
                    .find_map(|shape| {
                        let egui::Shape::Text(text) = &shape.shape else {
                            return None;
                        };
                        if text.galley.text() != title {
                            return None;
                        }
                        let rect = text.visual_bounding_rect();
                        assert!(
                            !text.galley.elided && screen.contains_rect(rect),
                            "{title} at {width}"
                        );
                        assert!(
                            shape.clip_rect.expand(1.0).contains_rect(rect),
                            "clipped {title} at {width}"
                        );
                        Some(rect.center())
                    })
                    .unwrap_or_else(|| panic!("Missing {title} at {width}"))
            };
            let buttons = ResultTab::ALL.map(|tab| locate(tab.title()));
            let last = buttons[buttons.len() - 1];
            if width == 320.0 {
                assert!(last.y > buttons[0].y);
            }
            if width == 960.0 {
                assert!((last.y - buttons[0].y).abs() < 2.0);
            }
            for pressed in [true, false] {
                draw(vec![
                    egui::Event::PointerMoved(last),
                    egui::Event::PointerButton {
                        pos: last,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            assert!(app.document().results.tab == ResultTab::Find);
        }
    }

    #[test]
    fn long_sidebar_rows_leave_room_for_the_scrollbar_in_both_themes() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let name = "long_file_name_that_does_not_fit_in_a_narrow_panel.sql";
        app.browser.files = file_panel::FileTree::fixture(name, 60);
        app.document_mut().sheet.text = format!("select {name} from dual;\n").repeat(60);

        for dark in [false, true] {
            crate::ui::theme::apply_style(&context, dark);
            for tab in [SideTab::Files, SideTab::Outline] {
                let mut render = |time| {
                    let input = egui::RawInput {
                        time: Some(time),
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(200.0, 300.0),
                        )),
                        ..Default::default()
                    };
                    let mut frame = context.run_ui(input, |ui| app.side_tab_content(ui, tab));
                    frame.textures_delta.clear();
                    frame.shapes
                };
                // Let the scroll area measure the overflow and finish showing the bar.
                let time = context.input(|input| input.time);
                let _ = render(time + 0.1);
                let _ = render(time + 0.2);
                let shapes = render(time + 1.0);
                let mut rows = 0;
                for shape in &shapes {
                    if let egui::Shape::Text(text) = &shape.shape
                        && text.galley.text().contains("long_file")
                    {
                        rows += 1;
                        assert!(text.galley.elided && text.galley.rows.len() == 1);
                        assert!(text.visual_bounding_rect().right() <= 200.0 - 14.0);
                    }
                }
                assert!(rows > 0, "no rows in {tab:?}");
            }
        }
    }

    #[test]
    fn deferred_value_is_loaded_before_export_preserves_the_original_cell() {
        let mut results = Results::default();
        let grid = Grid {
            title: "Query".into(),
            columns: vec![oracle::Column {
                name: "BODY".into(),
                data_type: "CLOB".into(),
            }],
            rows: vec![vec![Cell::DeferredLob(oracle::LobPreview::fixture(51))]],
            more: None,
        };
        results.add_grid(grid, None, Some("select fixture".into()));
        let grid = &results.grids[0].grid;
        let request = results.query_grid.copy_as(
            GridView::new(grid, false),
            OutputOptions {
                format: GridFormat::Json,
                headers: true,
            },
        );
        assert_eq!(request.deferred_lobs(grid), [51]);
        assert!(request.render(grid).is_err());
        results.apply_lob_previews(vec![(51, Cell::Text("first\nsecond".into()))]);
        let grid = &results.grids[0].grid;
        assert!(request.deferred_lobs(grid).is_empty());
        let json: serde_json::Value = serde_json::from_str(&request.render(grid).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"columns": ["BODY"], "rows": [["first\nsecond"]]})
        );
    }

    #[test]
    fn copying_a_previewed_lob_exports_all_bytes_without_replacing_the_preview() {
        let mut results = Results::default();
        results.add_grid(
            Grid {
                title: "Query".into(),
                columns: vec![oracle::Column {
                    name: "BODY".into(),
                    data_type: "CLOB".into(),
                }],
                rows: vec![vec![Cell::DeferredLob(oracle::LobPreview::fixture(7))]],
                more: None,
            },
            None,
            None,
        );
        results.apply_lob_previews(vec![(7, Cell::Preview("prefix…".into()))]);
        assert!(results.print_lobs().1.is_empty());
        let grid = &results.grids[0].grid;
        let full = format!("{}\nend", "é".repeat(80_000));
        for format in [GridFormat::Json, GridFormat::Csv] {
            let mut request = results.query_grid.copy_as(
                GridView::new(grid, false),
                OutputOptions {
                    format,
                    headers: true,
                },
            );
            assert_eq!(request.deferred_lobs(grid), [7]);
            request.explicit_options = true;
            assert!(request.render(grid).is_err());
            request.lob_values.insert(7, Cell::Text(full.clone()));
            assert!(request.deferred_lobs(grid).is_empty());
            let output = request.render(grid).unwrap();
            match format {
                GridFormat::Json => {
                    let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
                    assert!(parsed["rows"][0][0].as_str() == Some(&full));
                }
                _ => {
                    let record = csv::Reader::from_reader(output.as_bytes())
                        .records()
                        .next()
                        .unwrap()
                        .unwrap();
                    assert!(record.get(0) == Some(&full));
                }
            }
            assert_eq!(grid.rows[0][0].text(), "prefix…");
        }
    }

    #[test]
    fn a_progressive_page_stays_attached_to_its_original_result() {
        let make_grid = |value: &str, more| Grid {
            title: "Query".into(),
            columns: vec![oracle::Column {
                name: "ID".into(),
                data_type: "NUMBER".into(),
            }],
            rows: vec![vec![Cell::Number(value.into())]],
            more,
        };
        let mut results = Results::default();
        results.start_query(
            make_grid("1", Some(17)),
            "select first".into(),
            true,
            Some(Duration::from_millis(12)),
        );
        results.start_query(
            make_grid("3", None),
            "select second".into(),
            false,
            Some(Duration::from_millis(31)),
        );
        results.finish_query_page(17, make_grid("2", None), Some(Duration::from_millis(35)));
        assert_eq!(results.active, 1);
        assert_eq!(results.grids[0].grid.rows.len(), 2);
        assert_eq!(results.grids[0].grid.rows[1][0].text(), "2");
        assert_eq!(results.grids[0].page_ready, Some(Duration::from_millis(35)));
        assert_eq!(results.grids[1].grid.rows.len(), 1);
    }

    #[test]
    fn f6_switches_to_a_visible_grid_but_keeps_split_worksheet_navigation() {
        use crate::ui::dialogs::focus_tests::frame;
        use egui::{Key, Modifiers};
        for classic in [false, true] {
            let context = egui::Context::default();
            let mut app = App::initialize(&context, None, Vec::new());
            if classic {
                app.keymap = Some(
                    crate::ui::keymap_settings::load_keymap(include_str!(
                        "../../assets/classic.keymap"
                    ))
                    .unwrap()
                    .0,
                );
            }
            app.document_mut().results.add_grid(
                Grid {
                    title: "Query".into(),
                    columns: vec![oracle::Column {
                        name: "ID".into(),
                        data_type: "NUMBER".into(),
                    }],
                    rows: vec![vec![Cell::Number("1".into())]],
                    more: None,
                },
                None,
                None,
            );
            app.document().focus_editor(&context);
            frame(&mut app, &context, None);
            let next = Some((Key::F6, Modifiers::NONE));
            frame(&mut app, &context, next);
            assert!(app.document().results.has_grid_focus(&context));
            frame(&mut app, &context, Some((Key::F6, Modifiers::SHIFT)));
            assert!(app.document().editor_focused(&context));
            app.show_results = false;
            frame(&mut app, &context, next);
            assert!(app.document().editor_focused(&context));
            app.show_results = true;
            app.editor_command(super::super::EditorCommand::SplitEditor, &context);
            frame(&mut app, &context, None);
            let pane = context.memory(|memory| memory.focused());
            frame(&mut app, &context, next);
            assert!(app.document().editor_focused(&context));
            assert_ne!(pane, context.memory(|memory| memory.focused()));
        }
    }

    #[test]
    fn work_area_shortcuts_route_find_to_the_focused_grid_with_a_classic_keymap() {
        use crate::ui::dialogs::focus_tests::frame;
        use egui::{Context, Key, Modifiers};

        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.keymap = Some(
            crate::ui::keymap_settings::load_keymap(include_str!("../../assets/classic.keymap"))
                .unwrap()
                .0,
        );
        app.document_mut().results.add_grid(
            Grid {
                title: "Query".into(),
                columns: vec![oracle::Column {
                    name: "VALUE".into(),
                    data_type: "VARCHAR2".into(),
                }],
                rows: vec![vec![Cell::Text("fixture".into())]],
                more: None,
            },
            None,
            None,
        );
        app.document().focus_editor(&context);
        frame(&mut app, &context, None);
        let next = Some((Key::F6, Modifiers::CTRL));
        frame(&mut app, &context, next);
        assert_eq!(
            context.memory(|memory| memory.focused()),
            app.browser.tab_focus
        );
        frame(&mut app, &context, next);
        assert!(app.document().results.has_grid_focus(&context));
        frame(&mut app, &context, Some((Key::F, Modifiers::CTRL)));
        assert!(!app.find.open);
        frame(
            &mut app,
            &context,
            Some((Key::F6, Modifiers::CTRL | Modifiers::SHIFT)),
        );
        assert_eq!(
            context.memory(|memory| memory.focused()),
            app.browser.tab_focus
        );
        frame(
            &mut app,
            &context,
            Some((Key::F6, Modifiers::CTRL | Modifiers::SHIFT)),
        );
        assert!(app.document().editor_focused(&context));
    }

    #[test]
    fn keyboard_copy_as_cycles_inside_the_dialog_and_restores_grid_and_editor_focus() {
        use crate::ui::dialogs::focus_tests::frame;
        use egui::{Context, Key, Modifiers};
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.show_browser = false;
        app.document_mut().results.add_grid(
            Grid {
                title: "Query".into(),
                columns: vec![oracle::Column {
                    name: "ID".into(),
                    data_type: "NUMBER".into(),
                }],
                rows: vec![
                    vec![Cell::Number("1".into())],
                    vec![Cell::Number("2".into())],
                ],
                more: None,
            },
            None,
            Some("select id".into()),
        );
        frame(&mut app, &context, None);
        app.document().focus_editor(&context);
        frame(&mut app, &context, Some((Key::F6, Modifiers::CTRL)));
        assert!(app.document().results.has_grid_focus(&context));
        for (accept, modifier) in [(false, Modifiers::CTRL), (true, Modifiers::COMMAND)] {
            frame(
                &mut app,
                &context,
                Some((Key::C, modifier | Modifiers::SHIFT)),
            );
            frame(&mut app, &context, None);
            assert!(app.document().results.output_dialog_open());
            let format = context.memory(|m| m.focused()).unwrap();
            let modal = egui::Id::unique("query-grid-output");
            assert_eq!(context.read_response(format).unwrap().layer_id.id, modal);
            frame(&mut app, &context, Some((Key::Tab, Modifiers::NONE)));
            frame(&mut app, &context, None);
            assert_ne!(context.memory(|m| m.focused()), Some(format));
            frame(&mut app, &context, Some((Key::Tab, Modifiers::SHIFT)));
            frame(&mut app, &context, None);
            assert_eq!(context.memory(|m| m.focused()), Some(format));
            if accept {
                let mut found = false;
                for _ in 0..12 {
                    frame(&mut app, &context, Some((Key::Tab, Modifiers::NONE)));
                    let output = frame(&mut app, &context, None);
                    let Some(id) = context.memory(|m| m.focused()) else {
                        continue;
                    };
                    let response = context.read_response(id).unwrap();
                    assert_eq!(response.layer_id.id, modal);
                    if output.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(t) if t.galley.text()=="Copy" && response.rect.contains(t.visual_bounding_rect().center()))) {
                        found = true;
                        break;
                    }
                }
                assert!(found, "Copy must be reachable by Tab");
                frame(&mut app, &context, Some((Key::Enter, Modifiers::NONE)));
                let output = finish_test_grid_transfer(&mut app, &context);
                assert!(output.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text.contains('1') && text.contains('2'))));
            } else {
                frame(&mut app, &context, Some((Key::Escape, Modifiers::NONE)));
            }
            frame(&mut app, &context, None);
            frame(&mut app, &context, None);
            assert!(!app.document().results.output_dialog_open());
            assert!(app.document().results.has_grid_focus(&context));
        }
        frame(
            &mut app,
            &context,
            Some((Key::F6, Modifiers::CTRL | Modifiers::SHIFT)),
        );
        assert!(app.document().editor_focused(&context));
    }

    #[test]
    fn copying_a_result_uses_its_own_query_after_worksheet_edits_and_result_switches() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let grid = |number: &str| Grid {
            title: "Query".into(),
            columns: vec![oracle::Column {
                name: "ID".into(),
                data_type: "NUMBER".into(),
            }],
            rows: vec![vec![Cell::Number(number.into())], vec![Cell::Null]],
            more: None,
        };
        let query = "select id from previous_result";
        let results = &mut app.document_mut().results;
        results.add_grid(grid("1"), None, Some(query.into()));
        results.add_grid(grid("2"), None, Some("select id from last_result".into()));
        results.active = 0;
        let view = GridView::new(&results.grids[0].grid, false);
        let request = results.query_grid.copy_as(
            view,
            OutputOptions {
                format: GridFormat::Json,
                headers: true,
            },
        );
        app.document_mut().sheet.text = "select current_worksheet".into();
        app.perform_grid_output(&context, request);

        let mut request = app.document_mut().results.pending_output.take().unwrap();
        assert_eq!(request.table, "previous_result");
        request.explicit_options = true;
        request.include_query = true;
        request.include_table = true;
        app.perform_grid_output(&context, request);
        app.document_mut().results.active = 1;
        let frame = finish_test_grid_transfer(&mut app, &context);
        let copied = frame
            .platform_output
            .commands
            .iter()
            .find_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            })
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(copied).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "query": query, "table": "previous_result", "columns": ["ID"], "rows": [[1], [null]],
            })
        );
    }

    fn finish_test_grid_transfer(app: &mut App, context: &egui::Context) -> egui::FullOutput {
        let Some(GridTransferJob::Working(receive)) = app.grid_transfer.take() else {
            panic!("Expected a background grid transfer");
        };
        let mut event = Some(receive.recv_timeout(Duration::from_secs(15)).unwrap());
        let mut frame = context.run_ui(egui::RawInput::default(), |ui| {
            if let Some(event) = event.take() {
                app.finish_grid_transfer(ui.ctx(), event);
            }
        });
        frame.textures_delta.clear();
        frame
    }

    #[test]
    fn large_html_export_uses_the_requested_grid_after_the_worksheet_changes() {
        let context = egui::Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("result.html");
        std::fs::write(&destination, "previous file").unwrap();
        let rows = (0..100_000)
            .map(|row| vec![Cell::Number(row.to_string()), Cell::Text("A&B < C".into())])
            .collect();
        let grid = Grid {
            title: "Query".into(),
            columns: ["ID", "VALUE"]
                .into_iter()
                .map(|name| oracle::Column {
                    name: name.into(),
                    data_type: "VARCHAR2".into(),
                })
                .collect(),
            rows,
            more: None,
        };
        let view = GridView::new(&grid, false);
        let expected = view.export(&view.area(), GridFormat::Html, true).unwrap();
        let mut request = app.document().results.query_grid.request(
            view,
            Transfer::Export,
            GridFormat::Html,
            true,
            true,
            false,
        );
        request.path = Some(destination.clone());
        app.document_mut().results.add_grid(grid, None, None);
        app.perform_grid_output(&context, request);
        app.new_document("New worksheet".into(), None);
        let Some(GridTransferJob::Working(receive)) = app.grid_transfer.take() else {
            panic!("Expected a background grid transfer");
        };
        receive
            .recv_timeout(Duration::from_secs(15))
            .unwrap()
            .unwrap();
        assert!(std::fs::read_to_string(destination).unwrap() == expected);
        assert_eq!(app.document().sheet.text, "New worksheet");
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
        results.add_grid(page(0), None, Some("select id from demo".into()));
        results.add_grid(page(10_000), Some(0), None);
        results.add_grid(page(20_000), Some(0), None);
        let result = &results.grids[0];
        assert_eq!(result.query.as_deref(), Some("select id from demo"));
        let grid = &result.grid;
        assert_eq!(grid.rows.len(), 30_000);
        assert_eq!(grid.rows[0][0].text(), "0");
        assert_eq!(grid.rows[29_999][0].text(), "29999");
        assert!(grid.more.is_none());
    }
}
