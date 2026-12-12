mod canvas;
mod layout;

use std::collections::BTreeSet;

use eframe::egui::{
    self, Align, CentralPanel, Context, Frame, Layout as UiLayout, Panel, RichText, ScrollArea,
    TextEdit, Ui, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId,
};

use crate::oracle::{
    Error, Worker,
    diagram::{Catalog, CatalogEvent, CatalogLoad, CatalogStage},
};

use self::{
    canvas::{Camera, Selection},
    layout::{Columns, Layout},
};

const INITIAL_TABLE_LIMIT: usize = 12;

#[derive(Default)]
pub(super) struct Diagram {
    window: Option<Window>,
    pending: Option<CatalogLoad>,
}

impl Diagram {
    pub fn can_open(&self) -> bool {
        self.window.is_some() || self.pending.is_none()
    }

    pub fn open(
        &mut self,
        worker: &Worker,
        schema: String,
        selected: BTreeSet<String>,
        context: &Context,
    ) {
        if self.window.is_some() {
            context.send_viewport_cmd_to(viewport(), ViewportCommand::Focus);
            return;
        }
        if self.pending.is_some() {
            return;
        }
        self.window = Some(Window {
            schema,
            initial: selected,
            state: LoadState::Loading(CatalogStage::Connecting),
        });
        self.load(worker, context);
    }

    fn load(&mut self, worker: &Worker, context: &Context) {
        let Some(window) = &mut self.window else {
            return;
        };
        let wake = context.clone();
        window.state = match worker.load_diagram_catalog(window.schema.clone(), move || {
            wake.request_repaint_of(ViewportId::ROOT);
        }) {
            Ok(load) => {
                self.pending = Some(load);
                LoadState::Loading(CatalogStage::Connecting)
            }
            Err(error) => LoadState::Failed(catalog_error(error, CatalogStage::Connecting)),
        };
    }

    pub fn close(&mut self) {
        self.window = None;
        if let Some(load) = &self.pending {
            load.cancel();
        }
    }

    pub fn show(&mut self, context: &Context, worker: Option<&Worker>) {
        while let Some(event) = self.pending.as_ref().and_then(CatalogLoad::poll) {
            match event {
                CatalogEvent::Progress(stage) => {
                    if let Some(window) = &mut self.window {
                        window.state = LoadState::Loading(stage);
                    }
                }
                CatalogEvent::Finished(result) => {
                    self.pending = None;
                    if let Some(window) = &mut self.window
                        && let LoadState::Loading(stage) = window.state
                    {
                        window.state = match result {
                            Ok(catalog) => {
                                LoadState::Ready(Box::new(Model::new(catalog, &window.initial)))
                            }
                            Err(error) => LoadState::Failed(catalog_error(error, stage)),
                        };
                    }
                }
            }
        }
        let Some(window) = &mut self.window else {
            return;
        };
        let builder = ViewportBuilder::default()
            .with_title(format!("Schema Diagram — {}", window.schema))
            .with_inner_size([1050.0, 720.0])
            .with_min_inner_size([730.0, 410.0]);
        let action = context.show_viewport_immediate(viewport(), builder, |ui, class| {
            let native_close = class != ViewportClass::EmbeddedWindow
                && ui.input(|input| input.viewport().close_requested());
            let action = window.show(ui, worker.is_some());
            if native_close {
                WindowAction::Close
            } else {
                action
            }
        });
        match action {
            WindowAction::Close => {
                self.close();
                context.request_repaint();
            }
            WindowAction::Retry => {
                if let Some(worker) = worker {
                    self.load(worker, context);
                }
            }
            WindowAction::None => {}
        }
    }
}

fn viewport() -> ViewportId {
    ViewportId::from_hash_of("sqltools-schema-diagram")
}

fn catalog_error(error: Error, stage: CatalogStage) -> String {
    match error {
        Error::Timeout => format!(
            "The Oracle request timed out while reading {}.",
            stage.description()
        ),
        Error::Lost => "The diagram connection was lost.".into(),
        Error::Database { code, .. } => {
            format!("Oracle returned ORA-{code:05} while opening the diagram.")
        }
        error => error.to_string(),
    }
}

struct Window {
    schema: String,
    initial: BTreeSet<String>,
    state: LoadState,
}

enum LoadState {
    Loading(CatalogStage),
    Failed(String),
    Ready(Box<Model>),
}

enum WindowAction {
    None,
    Close,
    Retry,
}

impl Window {
    fn show(&mut self, ui: &mut Ui, can_retry: bool) -> WindowAction {
        let mut close = false;
        Panel::top("schema-diagram-toolbar")
            .resizable(false)
            .frame(Frame::new().fill(ui.visuals().panel_fill).inner_margin(8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.heading(&self.schema);
                    if let LoadState::Ready(model) = &mut self.state {
                        ui.separator();
                        if ui
                            .button("Fit")
                            .on_hover_text("Fit selected tables")
                            .clicked()
                        {
                            model.camera.fit();
                        }
                        if ui.button("−").on_hover_text("Zoom out").clicked() {
                            model.camera.zoom(0.83);
                        }
                        ui.label(format!("{}%", model.camera.percent()));
                        if ui.button("+").on_hover_text("Zoom in").clicked() {
                            model.camera.zoom(1.2);
                        }
                        ui.separator();
                        ui.label("Columns");
                        let mut columns = model.columns;
                        egui::ComboBox::from_id_salt("diagram-columns")
                            .selected_text(columns.label())
                            .show_ui(ui, |ui| {
                                for option in
                                    [Columns::Auto, Columns::All, Columns::Keys, Columns::Names]
                                {
                                    ui.selectable_value(&mut columns, option, option.label());
                                }
                            })
                            .response
                            .on_hover_text("Choose which columns to show on table cards");
                        if columns != model.columns {
                            model.columns = columns;
                            model.column_overrides.fill(None);
                            model.reflow(model.details.map(|details| details.table));
                        }
                    }
                    ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                        let button = if matches!(self.state, LoadState::Loading(_)) {
                            "Cancel"
                        } else {
                            "Close"
                        };
                        close = ui.button(button).clicked();
                    });
                });
            });

        let mut retry = false;
        match &mut self.state {
            LoadState::Ready(model) => model.show(ui),
            LoadState::Loading(stage) => {
                CentralPanel::default().show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(32.0);
                        ui.label(stage.message());
                        ui.add(egui::ProgressBar::new(stage.progress()).desired_width(360.0));
                    });
                });
            }
            LoadState::Failed(message) => {
                CentralPanel::default().show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(32.0);
                        ui.label(message.as_str());
                        retry = ui
                            .add_enabled(can_retry, egui::Button::new("Retry"))
                            .clicked();
                    });
                });
            }
        }
        if close {
            WindowAction::Close
        } else if retry {
            WindowAction::Retry
        } else {
            WindowAction::None
        }
    }
}

impl CatalogStage {
    fn description(self) -> &'static str {
        match self {
            Self::Connecting => "the connection details",
            Self::Tables => "tables",
            Self::Comments => "table and column comments",
            Self::Columns => "columns",
            Self::Constraints => "keys and constraints",
            Self::ConstraintColumns => "key columns",
            Self::Relationships => "table relationships",
        }
    }

    fn message(self) -> String {
        match self {
            Self::Connecting => "Connecting to Oracle…".into(),
            Self::Relationships => "Building table relationships…".into(),
            _ => format!("Reading {}…", self.description()),
        }
    }

    fn progress(self) -> f32 {
        self as u8 as f32 / (Self::Relationships as u8 as f32 + 1.0)
    }
}

fn status(ui: &mut Ui, message: &str) {
    CentralPanel::default().show(ui, |ui| {
        ui.centered_and_justified(|ui| ui.label(message));
    });
}

struct Model {
    catalog: Catalog,
    matches: Vec<String>,
    selected: Vec<bool>,
    filter: String,
    layout: Layout,
    columns: Columns,
    column_overrides: Vec<Option<Columns>>,
    incident: Vec<Vec<usize>>,
    camera: Camera,
    details: Option<Selection>,
    show_relationships: bool,
    relationship_filter: String,
    relationship_details: Option<usize>,
    highlighted: Option<usize>,
    scroll_to_column: bool,
}

enum Action {
    Fit,
    Select(Selection),
    Expand(usize),
    Inspect(usize, bool),
    Locate(usize),
    Columns(usize, Option<Columns>),
    Related(usize, RelatedVisibility),
    Hide(usize),
}

#[derive(Clone, Copy)]
enum RelatedVisibility {
    Show,
    Hide,
    Only,
}

enum RelationshipAction {
    Navigate(usize),
    Highlight(usize),
}

impl Model {
    fn new(catalog: Catalog, initial: &BTreeSet<String>) -> Self {
        let show_all = initial.is_empty() && catalog.tables.len() <= INITIAL_TABLE_LIMIT;
        let selected: Vec<_> = catalog
            .tables
            .iter()
            .map(|table| show_all || initial.contains(&table.name))
            .collect();
        let columns = Columns::Auto;
        let layout = Layout::arrange(&catalog, &selected, columns, &[]);
        let mut incident = vec![Vec::new(); catalog.tables.len()];
        for (id, link) in catalog.relationships.iter().enumerate() {
            incident[link.child].push(id);
            if link.parent != link.child {
                incident[link.parent].push(id);
            }
        }
        let column_overrides = vec![None; catalog.tables.len()];
        let matches = catalog
            .tables
            .iter()
            .map(|table| table.name.to_lowercase())
            .collect();
        Self {
            catalog,
            matches,
            selected,
            filter: String::new(),
            layout,
            columns,
            column_overrides,
            incident,
            camera: Camera::default(),
            details: None,
            show_relationships: false,
            relationship_filter: String::new(),
            relationship_details: None,
            highlighted: None,
            scroll_to_column: false,
        }
    }

    fn show(&mut self, ui: &mut Ui) {
        if self.catalog.tables.is_empty() {
            status(ui, "No visible tables in this schema.");
            return;
        }
        Panel::left("schema-diagram-tables")
            .resizable(true)
            .default_size(238.0)
            .size_range(170.0..=330.0)
            .frame(Frame::new().fill(ui.visuals().panel_fill).inner_margin(10))
            .show(ui, |ui| {
                let (changed, action) = self.table_picker(ui);
                if changed {
                    self.reflow(self.details.map(|details| details.table));
                }
                if let Some(action) = action {
                    self.apply(action);
                }
            });
        self.inspector(ui);
        Panel::bottom("schema-diagram-legend")
            .resizable(false)
            .frame(Frame::new().fill(ui.visuals().panel_fill).inner_margin(8))
            .show(ui, |ui| {
                let relationships = self.layout.relationship_count();
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{relationships} foreign keys in selection")).small(),
                    );
                    if self.highlighted.is_some() {
                        if ui.small_button("Show other links").clicked() {
                            self.highlighted = None;
                        }
                    } else if self.layout.focuses_relationships() {
                        ui.weak("Select or hover a table to show its links");
                    }
                    ui.separator();
                    canvas::legend(ui);
                });
            });
        CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
            let Self {
                camera,
                catalog,
                layout,
                details,
                highlighted,
                incident,
                selected,
                column_overrides,
                ..
            } = self;
            if let Some(action) =
                camera.show(ui, catalog, layout, *details, *highlighted, |ui, table| {
                    let related = incident[table]
                        .iter()
                        .map(|&id| catalog.relationships[id].other_table(table))
                        .filter(|&other| other != table);
                    table_menu(
                        ui,
                        table,
                        &catalog.tables[table].name,
                        column_overrides[table],
                        related.map(|other| selected[other]),
                    )
                })
            {
                self.apply(action);
                ui.ctx().request_repaint();
            }
        });
    }

    fn reflow(&mut self, anchor: Option<usize>) {
        let previous = self.layout.cards.as_slice();
        let center = anchor
            .and_then(|table| previous[table])
            .map(|card| card.min.to_vec2() - self.layout.size * 0.5);
        self.layout = Layout::arrange(
            &self.catalog,
            &self.selected,
            self.columns,
            &self.column_overrides,
        );
        if let Some((previous, next)) =
            center.zip(anchor.and_then(|table| self.layout.cards[table]))
        {
            self.camera
                .keep_position(previous, next.min.to_vec2() - self.layout.size * 0.5);
        } else {
            self.camera.fit();
        }
        if self
            .details
            .is_some_and(|details| !self.selected[details.table])
        {
            self.details = None;
        }
        if self.highlighted.is_some_and(|id| {
            let link = &self.catalog.relationships[id];
            !self.selected[link.child] || !self.selected[link.parent]
        }) {
            self.highlighted = None;
        }
    }

    fn apply(&mut self, action: Action) {
        let table_selection = |table| Selection {
            table,
            column: None,
        };
        match action {
            Action::Fit => self.camera.fit(),
            Action::Select(selection) => self.focus(selection, false),
            Action::Expand(table) => {
                self.column_overrides[table] = Some(Columns::All);
                self.reflow(Some(table));
                self.focus(table_selection(table), true);
            }
            Action::Inspect(table, relationships) => {
                self.focus(table_selection(table), false);
                self.show_relationships = relationships;
            }
            Action::Locate(table) => self.focus(table_selection(table), true),
            Action::Columns(table, columns) => {
                self.column_overrides[table] = columns;
                self.reflow(Some(table));
            }
            Action::Related(table, visibility) => {
                if matches!(visibility, RelatedVisibility::Only) {
                    self.selected.fill(false);
                }
                let show = !matches!(visibility, RelatedVisibility::Hide);
                for &id in &self.incident[table] {
                    self.selected[self.catalog.relationships[id].other_table(table)] = show;
                }
                self.selected[table] = true;
                self.highlighted = None;
                self.reflow(Some(table));
                self.focus(table_selection(table), false);
                if matches!(visibility, RelatedVisibility::Only) {
                    self.camera.fit();
                }
            }
            Action::Hide(table) => {
                self.selected[table] = false;
                self.reflow(self.details.map(|details| details.table));
            }
        }
    }

    fn focus(&mut self, selection: Selection, locate: bool) {
        if let Some(rect) = self.layout.cards[selection.table] {
            if self
                .details
                .is_none_or(|details| details.table != selection.table)
            {
                self.relationship_filter.clear();
                self.relationship_details = None;
                self.highlighted = None;
            }
            if selection.column.is_some() {
                self.show_relationships = false;
                self.highlighted = None;
            }
            if locate {
                self.camera.locate(rect);
            }
            self.details = Some(selection);
            self.scroll_to_column = selection.column.is_some();
        }
    }

    fn inspector(&mut self, ui: &mut Ui) {
        let Some(selection) = self.details else {
            return;
        };
        let jump = std::mem::take(&mut self.scroll_to_column);
        let mut close = false;
        let mut locate = None;
        Panel::right("schema-diagram-details")
            .resizable(true)
            .default_size(314.0)
            .size_range(210.0..=440.0)
            .frame(Frame::new().fill(ui.visuals().panel_fill).inner_margin(12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("Details");
                    ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                        close = ui.small_button("Close details").clicked()
                    });
                });
                ui.heading(&self.catalog.tables[selection.table].name);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.show_relationships, false, "Comments");
                    ui.selectable_value(&mut self.show_relationships, true, "Relationships");
                });
                ui.separator();
                if self.show_relationships {
                    locate = self.related_tables(ui, selection.table);
                } else {
                    self.comments(ui, selection, jump);
                }
            });
        if close {
            self.details = None;
            self.highlighted = None;
        } else if let Some(action) = locate {
            match action {
                RelationshipAction::Navigate(table) => {
                    if !self.selected[table] {
                        self.selected[table] = true;
                        self.reflow(Some(selection.table));
                    }
                    self.focus(
                        Selection {
                            table,
                            column: None,
                        },
                        true,
                    );
                }
                RelationshipAction::Highlight(id) => {
                    let other = self.catalog.relationships[id].other_table(selection.table);
                    if !self.selected[other] {
                        self.selected[other] = true;
                        self.reflow(Some(selection.table));
                    }
                    self.highlighted = Some(id);
                }
            }
            ui.ctx().request_repaint();
        }
    }

    fn comments(&self, ui: &mut Ui, selection: Selection, jump: bool) {
        let table = &self.catalog.tables[selection.table];
        ScrollArea::vertical()
            .id_salt(&table.name)
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                if self.layout.focuses_relationships() {
                    ui.label(format!(
                        "{} relationships in selection",
                        self.layout.table_relationship_count(selection.table)
                    ));
                }
                ui.label(RichText::new("Table comment").strong());
                show_comment(ui, table.comment.as_deref());
                ui.add_space(6.0);
                ui.separator();
                ui.strong("Columns");
                for (index, column) in table.columns.iter().enumerate() {
                    let active = selection.column == Some(index);
                    let fill = if active {
                        ui.visuals().selection.bg_fill
                    } else {
                        ui.visuals().panel_fill
                    };
                    let response = Frame::new()
                        .fill(fill)
                        .inner_margin(egui::Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            let key = column.key_label();
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(&column.name);
                                ui.weak(&column.data_type);
                                if !key.is_empty() {
                                    ui.strong(key);
                                }
                            });
                            if let Some(comment) = column
                                .comment
                                .as_deref()
                                .filter(|text| !text.trim().is_empty())
                            {
                                ui.add(egui::Label::new(comment).wrap().selectable(true));
                            }
                        })
                        .response;
                    if active && jump {
                        response.scroll_to_me(Some(Align::Center));
                    }
                    ui.separator();
                }
            });
    }

    fn related_tables(&mut self, ui: &mut Ui, table: usize) -> Option<RelationshipAction> {
        let visible = self.layout.table_relationship_count(table);
        let total = self.incident[table].len();
        ui.label(format!("{visible} of {total} foreign keys shown"));
        let mut action = None;
        if let Some(id) = self.relationship_details {
            let relationship = &self.catalog.relationships[id];
            let child = &self.catalog.tables[relationship.child];
            let parent = &self.catalog.tables[relationship.parent];
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&relationship.name).strong()).truncate())
                        .on_hover_text(&relationship.name);
                    ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Close").clicked() {
                            self.relationship_details = None;
                        }
                    });
                });
                let child_count = if relationship.child_unique {
                    "0..1"
                } else {
                    "0..many"
                };
                let parent_count = if relationship.parent_optional {
                    "0..1"
                } else {
                    "1"
                };
                ui.label(format!(
                    "{} ({child_count}) → {} ({parent_count})",
                    child.name, parent.name
                ));
                if !relationship.enabled {
                    ui.weak("Disabled constraint");
                }
                ScrollArea::vertical()
                    .id_salt(("fk-columns", id))
                    .max_height(112.0)
                    .show(ui, |ui| {
                        for &(source, target) in &relationship.columns {
                            ui.label(format!(
                                "{} → {}",
                                child.columns[source].name, parent.columns[target].name
                            ));
                        }
                    });
                if ui.small_button("Show link on canvas").clicked() {
                    action = Some(RelationshipAction::Highlight(id));
                }
            });
            ui.add_space(6.0);
        }
        ui.add(
            TextEdit::singleline(&mut self.relationship_filter)
                .hint_text("Filter tables or foreign keys…")
                .desired_width(f32::INFINITY),
        );
        let filter = self.relationship_filter.trim().to_lowercase();
        let mut related: Vec<_> = self.incident[table]
            .iter()
            .copied()
            .filter_map(|id| {
                let link = &self.catalog.relationships[id];
                let other = link.other_table(table);
                (self.matches[other].contains(&filter)
                    || link.name.to_lowercase().contains(&filter))
                .then_some((other, id))
            })
            .collect();
        related.sort_unstable();
        if related.is_empty() {
            ui.weak("No matching relationships.");
        }
        let height = ui.spacing().interact_size.y;
        ScrollArea::vertical()
            .id_salt(("schema-diagram-relationships", table))
            .auto_shrink([false; 2])
            .show_rows(ui, height, related.len(), |ui, rows| {
                for &(other, id) in &related[rows] {
                    ui.push_id(id, |ui| {
                        let link = &self.catalog.relationships[id];
                        let direction = if link.child == link.parent {
                            "Self-reference"
                        } else if link.child == table {
                            "References"
                        } else {
                            "Referenced by"
                        };
                        let name = &self.catalog.tables[other].name;
                        ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                            if ui
                                .selectable_label(self.relationship_details == Some(id), "FK")
                                .on_hover_text(format!("Inspect {}", link.name))
                                .clicked()
                            {
                                self.relationship_details = Some(id);
                            }
                            let label = if self.selected[other] {
                                format!("{direction} {name}")
                            } else {
                                format!("{direction} {name} (hidden)")
                            };
                            let entry = egui::Button::selectable(false, label).truncate();
                            if ui
                                .add(entry)
                                .on_hover_text(format!(
                                    "{direction} {name}\n{}\nShow and locate table",
                                    link.name
                                ))
                                .clicked()
                            {
                                action = Some(RelationshipAction::Navigate(other));
                            }
                        });
                    });
                }
            });
        action
    }

    fn table_picker(&mut self, ui: &mut Ui) -> (bool, Option<Action>) {
        let shown = self.selected.iter().filter(|&&selected| selected).count();
        ui.label(
            RichText::new(format!(
                "Tables · {shown} of {} shown",
                self.catalog.tables.len()
            ))
            .strong(),
        );
        ui.add_space(3.0);
        let filter = ui.add(
            TextEdit::singleline(&mut self.filter)
                .hint_text("Filter tables…")
                .desired_width(f32::INFINITY),
        );
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            filter.request_focus();
        }
        let needle = self.filter.trim().to_lowercase();
        let visible: Vec<_> = self
            .matches
            .iter()
            .enumerate()
            .filter_map(|(index, name)| name.contains(&needle).then_some(index))
            .collect();
        let mut changed = false;
        let mut locate = None;
        let mut action = None;
        if filter.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            locate = visible.first().copied();
        }
        ui.horizontal_wrapped(|ui| {
            let show = if needle.is_empty() {
                "Show all"
            } else {
                "Show matches"
            };
            if ui
                .add_enabled(
                    visible.iter().any(|&index| !self.selected[index]),
                    egui::Button::new(show),
                )
                .clicked()
            {
                for &index in &visible {
                    self.selected[index] = true;
                }
                changed = true;
            }
            if ui
                .add_enabled(shown > 0, egui::Button::new("Clear").truncate())
                .clicked()
            {
                self.selected.fill(false);
                changed = true;
            }
        });
        ui.separator();
        if visible.is_empty() {
            ui.label("No matching tables.");
        }
        let height = ui.spacing().interact_size.y;
        ScrollArea::vertical().auto_shrink([false; 2]).show_rows(
            ui,
            height,
            visible.len(),
            |ui, rows| {
                for &index in &visible[rows] {
                    let name = &self.catalog.tables[index].name;
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .small_button("Locate")
                                    .on_hover_text(format!("Locate {name} and open details"))
                                    .clicked()
                                {
                                    locate = Some(index);
                                }
                                let label = egui::WidgetText::from(name.as_str()).into_galley(
                                    ui,
                                    Some(egui::TextWrapMode::Truncate),
                                    (ui.available_width() - 27.0).max(10.0),
                                    egui::TextStyle::Body,
                                );
                                ui.with_layout(UiLayout::left_to_right(Align::Center), |ui| {
                                    let row = ui
                                        .checkbox(&mut self.selected[index], label)
                                        .on_hover_text(name);
                                    changed |= row.changed();
                                    row.context_menu(|menu| {
                                        if self.selected[index] {
                                            let related = self.incident[index]
                                                .iter()
                                                .map(|&id| {
                                                    self.catalog.relationships[id]
                                                        .other_table(index)
                                                })
                                                .filter(|&other| other != index)
                                                .map(|other| self.selected[other]);
                                            action = table_menu(
                                                menu,
                                                index,
                                                name,
                                                self.column_overrides[index],
                                                related,
                                            );
                                        } else if menu.button("Show and locate table").clicked() {
                                            locate = Some(index);
                                            menu.close();
                                        }
                                    });
                                });
                            });
                        });
                    });
                }
            },
        );
        if let Some(table) = locate {
            changed |= !self.selected[table];
            self.selected[table] = true;
            action = Some(Action::Locate(table));
        }
        (changed, action)
    }
}

fn table_menu(
    ui: &mut Ui,
    table: usize,
    name: &str,
    columns: Option<Columns>,
    related: impl Iterator<Item = bool>,
) -> Option<Action> {
    ui.set_min_width(234.0);
    ui.add(egui::Label::new(RichText::new(name).strong()).truncate())
        .on_hover_text(name);
    ui.separator();
    let (mut has_visible, mut has_hidden) = (false, false);
    for visible in related {
        has_visible |= visible;
        has_hidden |= !visible;
    }
    let mut action = None;
    for (label, enabled, choice) in [
        (
            "Show related tables",
            has_hidden,
            Action::Related(table, RelatedVisibility::Show),
        ),
        (
            "Hide related tables",
            has_visible,
            Action::Related(table, RelatedVisibility::Hide),
        ),
        (
            "Show only this table and related",
            has_visible || has_hidden,
            Action::Related(table, RelatedVisibility::Only),
        ),
    ] {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            action = Some(choice);
        }
    }
    ui.separator();
    for (label, choice) in [
        ("Expand all columns", Action::Expand(table)),
        (
            "Show key columns",
            Action::Columns(table, Some(Columns::Keys)),
        ),
        (
            "Collapse columns",
            Action::Columns(table, Some(Columns::Names)),
        ),
        ("Center on table", Action::Locate(table)),
        ("Table and column comments", Action::Inspect(table, false)),
        ("Inspect relationships", Action::Inspect(table, true)),
    ] {
        if ui.button(label).clicked() {
            action = Some(choice);
        }
    }
    if columns.is_some() && ui.button("Use diagram column setting").clicked() {
        action = Some(Action::Columns(table, None));
    }
    ui.separator();
    if ui.button("Hide this table").clicked() {
        action = Some(Action::Hide(table));
    }
    if action.is_some() {
        ui.close();
    }
    action
}

fn show_comment(ui: &mut Ui, comment: Option<&str>) {
    if let Some(comment) = comment.filter(|text| !text.trim().is_empty()) {
        ui.add(egui::Label::new(comment).wrap().selectable(true));
    } else {
        ui.weak("No comment");
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

    use super::*;
    use crate::oracle::diagram::{Column, Relationship, Table};

    #[test]
    fn context_actions_show_and_hide_direct_neighbors_in_both_directions() {
        let catalog = Catalog {
            tables: ["CUSTOMERS", "ORDERS", "ORDER_LINES", "PRODUCTS", "REGIONS"]
                .into_iter()
                .map(|name| Table {
                    name: name.into(),
                    comment: None,
                    columns: Vec::new(),
                })
                .collect(),
            relationships: [(1, 0), (1, 1), (2, 1), (2, 3)]
                .into_iter()
                .map(|(child, parent)| Relationship {
                    child,
                    parent,
                    ..Default::default()
                })
                .collect(),
        };
        let mut model = Model::new(
            catalog,
            &BTreeSet::from([String::from("ORDERS"), String::from("REGIONS")]),
        );
        model.apply(Action::Related(1, RelatedVisibility::Show));
        assert_eq!(model.selected, [true, true, true, false, true]);
        assert_eq!(model.layout.relationship_count(), 3);
        model.apply(Action::Related(1, RelatedVisibility::Hide));
        assert_eq!(model.selected, [false, true, false, false, true]);
        assert_eq!(model.layout.relationship_count(), 1);
        model.apply(Action::Related(1, RelatedVisibility::Only));
        assert_eq!(model.selected, [true, true, true, false, false]);
    }

    #[test]
    fn unchecking_a_table_removes_its_relationship_from_the_canvas() {
        let context = Context::default();
        let catalog = Catalog {
            tables: ["CUSTOMERS", "ORDERS"]
                .into_iter()
                .map(|name| Table {
                    name: name.into(),
                    comment: Some(format!("Notes for {name}")),
                    columns: vec![Column {
                        name: "ID".into(),
                        data_type: "NUMBER".into(),
                        comment: Some("Primary identifier".into()),
                        primary: true,
                        ..Column::default()
                    }],
                })
                .collect(),
            relationships: vec![Relationship {
                child: 1,
                parent: 0,
                enabled: true,
                ..Default::default()
            }],
        };
        let mut diagram = Diagram {
            window: Some(Window {
                schema: "SHOP".into(),
                initial: BTreeSet::new(),
                state: LoadState::Ready(Box::new(Model::new(catalog, &BTreeSet::new()))),
            }),
            pending: None,
        };
        let mut paint = |events| {
            let mut frame = context.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 850.0))),
                    events,
                    ..Default::default()
                },
                |ui| diagram.show(ui.ctx(), None),
            );
            frame.textures_delta.clear();
            frame.shapes
        };
        let _ = paint(Vec::new());
        let _ = paint(Vec::new());
        let initial = paint(Vec::new());
        assert!(
            initial
                .iter()
                .any(|item| matches!(item.shape, Shape::CubicBezier(_)))
        );
        let checkbox = initial
            .iter()
            .filter_map(|item| match &item.shape {
                Shape::Text(text) if text.galley.text() == "ORDERS" => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .min_by(|a, b| a.x.total_cmp(&b.x))
            .expect("ORDERS checkbox");
        let _ = paint(vec![Event::PointerMoved(checkbox)]);
        let _ = paint(vec![Event::PointerButton {
            pos: checkbox,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        let _ = paint(vec![Event::PointerButton {
            pos: checkbox,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        let after = paint(Vec::new());
        assert!(
            !after
                .iter()
                .any(|item| matches!(item.shape, Shape::CubicBezier(_)))
        );
        let Some(Window {
            state: LoadState::Ready(model),
            ..
        }) = &diagram.window
        else {
            panic!("Expected the diagram to remain open");
        };
        assert_eq!(model.selected, [true, false]);
    }

    #[test]
    fn a_secondary_click_opens_table_actions_and_hides_neighbors() {
        let catalog = Catalog {
            tables: ["CUSTOMERS", "ORDERS"]
                .into_iter()
                .map(|name| Table {
                    name: name.into(),
                    comment: None,
                    columns: Vec::new(),
                })
                .collect(),
            relationships: vec![Relationship {
                child: 1,
                parent: 0,
                enabled: true,
                ..Relationship::default()
            }],
        };
        let context = Context::default();
        let mut model = Model::new(catalog, &BTreeSet::new());
        let mut frame = |events| {
            let mut output = context.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 850.0))),
                    events,
                    ..RawInput::default()
                },
                |ui| model.show(ui),
            );
            output.textures_delta.clear();
            output.shapes
        };
        let _ = frame(Vec::new());
        let position = |shapes: &[egui::epaint::ClippedShape], label: &str| {
            shapes
                .iter()
                .filter_map(|item| match &item.shape {
                    Shape::Text(text) if text.galley.text() == label => {
                        Some(text.pos + text.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .max_by(|a, b| a.x.total_cmp(&b.x))
                .expect("visible diagram label")
        };
        let orders = position(&frame(Vec::new()), "ORDERS");
        let mut click = |pos, button| {
            let _ = frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                let _ = frame(vec![Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            frame(Vec::new())
        };
        let menu = click(orders, PointerButton::Secondary);
        let hide = position(&menu, "Hide related tables");
        let _ = click(hide, PointerButton::Primary);
        assert_eq!(model.selected, [false, true]);
        assert_eq!(model.layout.relationship_count(), 0);
    }
}
