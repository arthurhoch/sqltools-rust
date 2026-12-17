mod drag;
pub(super) mod format;
use super::grid_style::color;
use crate::workspace::grid::{Appearance, GridSettings};
mod navigation;
mod printing;
mod rows;
mod search;
mod selection;
mod value_panel;

use std::{collections::HashMap, io, ops::Range, sync::Arc};

use eframe::egui::{
    self, Align2, Color32, CursorIcon, DragAndDrop, Id, Key, Modifiers, Pos2, Rect, Response,
    Sense, Stroke, Ui, Vec2, pos2, vec2,
};

use crate::oracle::{Cell, Grid, GridArea, GridFormat, GridOutput, GridView};
use crate::ui::theme::paint_sort_indicator;

use super::GridDrop;
#[cfg(test)]
use super::grid_font;
use navigation::Page;
pub(super) use navigation::RecordMove;
use rows::{SortColumn, SortedRows};
use search::{Direction, Search};
use selection::{CellMask, Point, Selection};

const ROW_HEIGHT: f32 = 16.0;
const MIN_COLUMN: f32 = 40.0;
const MAX_COLUMN: f32 = 1200.0;
const DRAG_PREVIEW_BYTES: usize = 512;
const DRAG_PREVIEW_LINES: usize = 6;

#[derive(Clone, Copy)]
pub(super) enum Transfer {
    Copy,
    Open,
    Export,
    ExportAndOpen,
    Preview,
}

impl Transfer {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Open => "Open in Editor",
            Self::Export => "Export",
            Self::ExportAndOpen => "Export and Shell Open",
            Self::Preview => "Open in Default Viewer",
        }
    }
}

pub(super) struct OutputRequest {
    pub(super) options: crate::oracle::ExportOptions,
    pub(super) path: Option<std::path::PathBuf>,
    pub operation: Transfer,
    pub format: GridFormat,
    pub headers: bool,
    pub area: GridArea,
    pub choose_format: bool,
    pub explicit_options: bool,
    pub include_query: bool,
    pub include_table: bool,
    pub table: String,
    pub(super) lob_values: HashMap<u64, Cell>,
    transposed: bool,
    order: Option<Arc<[usize]>>,
    cells: Option<CellMask>,
}

impl OutputRequest {
    pub(super) fn file_export(
        self,
        path: std::path::PathBuf,
        grid: Arc<Grid>,
        query: Option<&str>,
    ) -> crate::oracle::GridFileExport {
        let headers = self.headers
            && (self.explicit_options
                || self.format == GridFormat::Json
                || self.area.rows.len() != 1
                || self.area.columns.len() != 1);
        crate::oracle::GridFileExport {
            options: self.options,
            path,
            grid,
            headers,
            format: self.format,
            area: self.area,
            transposed: self.transposed,
            order: self.order,
            included: self
                .cells
                .map(|cells| Box::new(move |row, column| cells.contains(row, column)) as _),
            query: query
                .filter(|_| self.explicit_options && self.include_query)
                .map(str::to_owned),
            table: (self.explicit_options && self.include_table)
                .then(|| self.table.trim().to_owned()),
        }
    }

    pub(super) fn deferred_lobs(&self, grid: &Grid) -> Vec<u64> {
        let view = GridView::new(grid, self.transposed)
            .with_order(self.order.as_deref())
            .with_lob_values(&self.lob_values);
        self.area
            .rows
            .clone()
            .flat_map(|row| {
                self.area.columns.clone().filter_map(move |column| {
                    if self
                        .cells
                        .as_ref()
                        .is_some_and(|cells| !cells.contains(row, column))
                    {
                        return None;
                    }
                    match view.cell(row, column) {
                        Some(Cell::DeferredLob(lob)) => Some(lob.id()),
                        _ => None,
                    }
                })
            })
            .collect()
    }

    pub(super) fn render(&self, grid: &Grid) -> io::Result<String> {
        self.render_result(grid, None)
    }

    pub(super) fn render_result(&self, grid: &Grid, query: Option<&str>) -> io::Result<String> {
        let view = GridView::new(grid, self.transposed)
            .with_order(self.order.as_deref())
            .with_lob_values(&self.lob_values);
        let render = |view: GridView<'_>| {
            let view = view.configured(&self.options);
            if self.explicit_options {
                view.export_with(
                    &self.area,
                    self.format,
                    GridOutput {
                        headers: self.headers,
                        query: query.filter(|_| self.include_query),
                        table: self.include_table.then_some(self.table.trim()),
                    },
                )
            } else {
                view.export(&self.area, self.format, self.headers)
            }
        };
        if let Some(cells) = &self.cells {
            render(view.with_mask(&|row, column| cells.contains(row, column)))
        } else {
            render(view)
        }
    }
}

pub(super) enum GridEvent {
    FormatOptions,
    InsertColumn(String),
    Output(Box<OutputRequest>),
    Cell(String, String),
    DeferredCell(String, u64),
    Error(String),
}

#[derive(Default)]
struct Columns {
    fit_data: Option<bool>,
    font: Appearance,
    pivot_label: Option<(f32, f32)>,
    edges: Vec<f32>,
    widths: Vec<f32>,
    resize: Option<(usize, f32)>,
}

impl Columns {
    fn row_label_width(&mut self, ui: &Ui, view: GridView<'_>) -> f32 {
        if !view.transposed {
            let rows = view.size().0;
            return if rows < 100_000 && self.font.pixels() <= 11.0 {
                45.0
            } else {
                (font_width(ui, self.font, &"8".repeat(rows.to_string().len())) + 12.0).max(45.0)
            };
        }
        // Column metadata is stable until reset_orientation, including during Fetch More.
        let scale = ui.ctx().pixels_per_point();
        if self.pivot_label.is_none_or(|(dpi, _)| dpi != scale) {
            let width = view
                .grid
                .columns
                .iter()
                .map(|column| font_width(ui, self.font, &column.name) + 22.0)
                .fold(font_width(ui, self.font, "Column") + 10.0, f32::max);
            self.pivot_label = Some((scale, width.ceil()));
        }
        self.pivot_label
            .map_or(0.0, |(_, width)| width.min(ui.available_width() / 3.0))
    }

    fn layout(&mut self, view: GridView<'_>) {
        let count = view.size().1;
        if self.widths.len() != count || self.edges.is_empty() {
            self.widths.truncate(count);
            while self.widths.len() < count {
                let column = self.widths.len();
                let width =
                    if !view.transposed && view.grid.columns[column].name.ends_with("OUTPUT") {
                        740.0
                    } else {
                        135.0
                    };
                self.widths.push(width);
            }
            self.update_edges();
        }
    }

    fn update_edges(&mut self) {
        self.edges.clear();
        self.edges.push(0.0);
        let mut total = 0.0;
        self.edges.extend(self.widths.iter().map(|width| {
            total += width;
            total
        }));
    }

    fn visible(&self, clip: Range<f32>) -> Range<usize> {
        let start = self
            .edges
            .partition_point(|&edge| edge <= clip.start)
            .saturating_sub(1)
            .min(self.widths.len());
        let end = self
            .edges
            .partition_point(|&edge| edge < clip.end)
            .min(self.widths.len());
        start..end
    }
}

#[derive(Default)]
pub(super) struct GridState {
    settings: crate::workspace::grid::GridSettings,
    widths: HashMap<String, f32>,
    pub(super) show_value: bool,
    value_panel: value_panel::ValuePanel,
    selection: Selection,
    selecting: Option<drag::Drag>,
    drag_offset: Option<Vec2>,
    drag_press: Option<Pos2>,
    selection_explicit: bool,
    reset_scroll: bool,
    reveal_focus: bool,
    record_page: Page,
    columns: Columns,
    sorted_rows: Option<SortedRows>,
    search: Search,
    focus_id: Option<Id>,
}

impl GridState {
    pub(super) fn reset_view(&mut self) {
        self.reset_orientation();
        self.sorted_rows = None;
        self.search = Search::default();
    }

    pub(super) fn reset_orientation(&mut self) {
        self.value_panel.reset_scroll();
        self.selection = Selection::default();
        self.columns = Columns::default();
        self.selecting = None;
        self.drag_offset = None;
        self.drag_press = None;
        self.selection_explicit = false;
        self.reset_scroll = true;
        self.reveal_focus = false;
        self.record_page = Page::default();
        self.focus_id = None;
        self.search.data_changed();
    }

    fn order(&self) -> Option<Arc<[usize]>> {
        self.sorted_rows
            .as_ref()
            .map(|sorted| sorted.indices.clone())
    }

    fn set_sort(&mut self, view: GridView<'_>, sort: Option<SortColumn>) {
        self.value_panel.reset_scroll();
        let before = self.order();
        self.sorted_rows = sort.map(|sort| SortedRows::new(view.grid, sort));
        if self.selection_explicit {
            let after = self.order();
            self.selection.rebase(
                view.with_order(before.as_deref()),
                view.with_order(after.as_deref()),
            );
        }
        self.reset_scroll = true;
        self.search.data_changed();
    }

    pub(super) fn rows_appended(&mut self, grid: &Grid, transposed: bool) {
        self.search.data_changed();
        let Some(sorted) = &mut self.sorted_rows else {
            return;
        };
        let before = sorted.indices.clone();
        sorted.append(grid);
        if self.selection_explicit && before.len() != sorted.indices.len() {
            let view = GridView::new(grid, transposed);
            self.selection.rebase(
                view.with_order(Some(&before)),
                view.with_order(Some(&sorted.indices)),
            );
        }
    }

    pub(super) fn values_loaded(&mut self, view: GridView<'_>) {
        if let Some(sort) = self.sorted_rows.as_ref().map(|sorted| sorted.sort) {
            self.set_sort(view, Some(sort));
        } else {
            self.search.data_changed();
        }
    }

    pub(super) fn open_search(&mut self) {
        self.search.open();
    }

    pub(super) fn has_focus(&self, context: &egui::Context) -> bool {
        self.focus_id
            .is_some_and(|id| context.memory(|memory| memory.has_focus(id)))
    }

    pub(super) fn focus_target(&self) -> Option<Id> {
        self.focus_id
    }

    pub(super) fn find_shortcuts(&mut self, context: &egui::Context) -> bool {
        let Some(id) = self.focus_id else {
            return false;
        };
        let text = Search::field_id(id);
        let (grid_focused, search_focused) = context.memory(|memory| {
            (
                memory.has_focus(id),
                self.search.open && memory.has_focus(text),
            )
        });
        if !grid_focused && !search_focused {
            return false;
        }
        use super::super::editor::consume_exact_key;
        let handled = context.input_mut(|input| {
            if consume_exact_key(input, Modifiers::COMMAND, Key::F)
                || consume_exact_key(input, Modifiers::CTRL, Key::F)
            {
                self.open_search();
            } else if consume_exact_key(input, Modifiers::NONE, Key::F3) {
                self.search.step(Direction::Next);
            } else if consume_exact_key(input, Modifiers::SHIFT, Key::F3) {
                self.search.step(Direction::Previous);
            } else if search_focused && consume_exact_key(input, Modifiers::NONE, Key::Escape) {
                self.search.close();
            } else {
                return false;
            }
            true
        });
        if search_focused && !self.search.open {
            context.memory_mut(|memory| memory.request_focus(id));
        }
        handled
    }

    pub(super) fn copy_as(&self, view: GridView<'_>, options: OutputOptions) -> OutputRequest {
        let scope = if self.selection_explicit {
            Scope::Selection
        } else {
            Scope::All
        };
        self.request_scope(view, Transfer::Copy, options, scope, true)
    }

    pub(super) fn request(
        &self,
        view: GridView<'_>,
        operation: Transfer,
        format: GridFormat,
        headers: bool,
        all: bool,
        choose_format: bool,
    ) -> OutputRequest {
        self.request_scope(
            view,
            operation,
            OutputOptions { format, headers },
            if all { Scope::All } else { Scope::Selection },
            choose_format,
        )
    }

    fn request_scope(
        &self,
        view: GridView<'_>,
        operation: Transfer,
        options: OutputOptions,
        scope: Scope,
        choose_format: bool,
    ) -> OutputRequest {
        let order = self.order();
        let view = view.with_order(order.as_deref());
        let selection = self.selection.area(view);
        let single = selection.rows.len() == 1 && selection.columns.len() == 1;
        let individual = self.selection.has_cell_changes();
        let default_full = single && !individual && !matches!(operation, Transfer::Copy);
        let mut area = if scope == Scope::All || default_full {
            view.area()
        } else {
            selection
        };
        let (rows, columns) = view.size();
        let keep_selected_records = match scope {
            Scope::Selection => !default_full && !individual,
            Scope::All => false,
            Scope::Rows => {
                area.columns = 0..columns;
                if individual {
                    area.rows = self.selection.focus.row..self.selection.focus.row + 1;
                }
                !view.transposed && !individual
            }
            Scope::Columns => {
                area.rows = 0..rows;
                if individual {
                    area.columns = self.selection.focus.column..self.selection.focus.column + 1;
                }
                view.transposed && !individual
            }
        };
        let records = keep_selected_records
            .then(|| self.selection.compact_records(view, &mut area))
            .flatten();
        let cells = if scope == Scope::Selection {
            self.selection.cell_mask(view)
        } else {
            None
        };
        OutputRequest {
            options: self.settings.export.clone(),
            path: None,
            operation,
            format: options.format,
            headers: options.headers,
            area,
            choose_format,
            explicit_options: false,
            include_query: false,
            include_table: false,
            table: String::new(),
            lob_values: HashMap::new(),
            transposed: view.transposed,
            order: records.map(Arc::from).or(order),
            cells,
        }
    }

    pub(super) fn select_all(&mut self, view: GridView<'_>) {
        self.selection.set(&view.area());
        self.selection_explicit = true;
    }

    pub(super) fn selected_headers(&self, view: GridView<'_>) -> String {
        view.column_list(&self.selection.area(view))
    }

    pub(super) fn fit_data(&self) -> Option<bool> {
        self.columns.fit_data
    }

    fn fitted_width(&self, ui: &Ui, view: GridView<'_>, col: usize, rows: usize) -> f32 {
        let indicator = if !view.transposed && sort_descending(self, col).is_some() {
            14.0
        } else {
            0.0
        };
        let face = self.settings.appearance[0];
        let mut widest = if self.settings.narrow && rows != 0 {
            0.0
        } else {
            font_width(ui, face, &view.header(col)) + indicator
        };
        for row in 0..rows {
            if widest >= MAX_COLUMN {
                break;
            }
            if let Some(cell) = view.cell(row, col) {
                let text =
                    format::display(&self.settings, cell, &view.metadata(row, col).data_type);
                widest = widest.max(font_width(ui, face, &text));
            }
        }
        let max = (self.settings.max_column.clamp(1, 255) as f32 * face.pixels() * 0.65 + 14.0)
            .clamp(MIN_COLUMN, MAX_COLUMN);
        (widest.ceil() + 14.0).clamp(MIN_COLUMN, if rows > 0 { max } else { MAX_COLUMN })
    }

    pub(super) fn configure(&mut self, settings: &GridSettings) {
        if self.settings != *settings {
            if self.settings.appearance[0] != settings.appearance[0]
                || self.settings.lines != settings.lines
                || self.settings.max_column != settings.max_column
                || self.settings.narrow != settings.narrow
                || self.settings.masks != settings.masks
                || self.settings.export.lowercase != settings.export.lowercase
            {
                self.columns = Columns::default();
                self.reveal_focus = true;
            }
            if !settings.remember_width {
                self.widths.clear();
            }
            self.settings.clone_from(settings);
        }
    }

    fn layout_columns(&mut self, ui: &Ui, view: GridView<'_>) {
        self.columns.font = self.settings.appearance[0];
        let initial = self.columns.edges.is_empty();
        self.columns.layout(view);
        let (rows, columns) = view.size();
        // Bound first paint even when a rotated result contains thousands of records.
        if initial && !view.transposed && columns > 0 {
            let sample = rows.min(16).min(1024 / columns);
            for col in 0..columns {
                if let Some(width) = self.widths.get(&view.grid.columns[col].name) {
                    self.columns.widths[col] = *width;
                } else if columns <= 512 && !view.grid.columns[col].name.ends_with("OUTPUT") {
                    self.columns.widths[col] = self.fitted_width(ui, view, col, sample).min(420.0);
                }
            }
            self.columns.update_edges();
        }
    }

    pub(super) fn fit_columns(&mut self, ui: &Ui, view: GridView<'_>, include_data: bool) {
        let order = self.order();
        let view = view
            .with_order(order.as_deref())
            .configured(&self.settings.export);
        self.columns.layout(view);
        let (rows, columns) = view.size();
        if !view.transposed {
            for field in &view.grid.columns {
                self.widths.remove(&field.name);
            }
        }
        self.columns.fit_data = Some(include_data);
        for col in 0..columns {
            self.columns.widths[col] =
                self.fitted_width(ui, view, col, if include_data { rows } else { 0 });
        }
        self.columns.update_edges();
        self.reveal_focus = true;
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Scope {
    Selection,
    All,
    Rows,
    Columns,
}

#[derive(Clone, Copy)]
pub(super) struct OutputOptions {
    pub format: GridFormat,
    pub headers: bool,
}

pub(super) fn show(
    ui: &mut Ui,
    id: &str,
    view: GridView<'_>,
    state: &mut GridState,
    options: OutputOptions,
) -> Option<GridEvent> {
    let id = ui.make_persistent_id(id);
    state.focus_id = Some(id);
    let order = state.order();
    let view = view.with_order(order.as_deref());
    state.search.show(ui, id);
    let match_point = state.search.navigate(ui, view, state.selection.focus);
    if let Some(point) = match_point {
        state.selection.select(point, false);
        state.selection_explicit = true;
    }
    let (rows, columns) = view.size();
    state.layout_columns(ui, view);
    let focus = state.selection.focus;
    let value_event = if state.show_value {
        state.value_panel.show(ui, id, view, focus)
    } else {
        None
    };
    let height = ui.available_height();
    let row_label_width = state.columns.row_label_width(ui, view);
    let appearance = state.settings.appearance[0];
    let font_height = ui
        .fonts_mut(|fonts| fonts.row_height(&appearance.font()))
        .ceil();
    let line_height = ROW_HEIGHT
        .max(appearance.pixels() + 5.0)
        .max(font_height + 2.0);
    let header_height = line_height;
    let row_height = line_height * state.settings.lines.clamp(1, 16) as f32;
    let body_height = rows as f32 * row_height;
    let body_width = state.columns.edges.last().copied().unwrap_or_default();
    let mut event = None;
    let mut resize_to = None;
    let mut sort = None;
    let mut scroll = egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false])
        .max_height(height)
        .content_margin(0);
    if !ui.input(|i| i.focused && (i.pointer.primary_down() || i.pointer.primary_released())) {
        state.selecting = None;
        state.drag_offset = None;
        state.drag_press = None;
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        state.drag_offset = None;
    }
    if let Some(offset) = state.drag_offset.take() {
        scroll = scroll.scroll_offset(offset);
    }
    if std::mem::take(&mut state.reset_scroll) {
        scroll = scroll.scroll_offset(Vec2::ZERO);
    }
    scroll.show_viewport(ui, |ui, viewport| {
        let origin = ui.cursor().min;
        ui.set_min_size(vec2(
            row_label_width + body_width,
            header_height + body_height,
        ));
        let grid_response = ui.interact(
            Rect::from_min_size(origin, Vec2::ZERO),
            id,
            Sense::focusable_noninteractive(),
        );
        let header_origin = origin + viewport.min.to_vec2();
        let body_clip = Rect::from_min_max(
            header_origin + vec2(row_label_width, header_height),
            origin + viewport.max.to_vec2(),
        );
        let body_rows_start = (viewport.top() / row_height).floor() as usize;
        let body_rows_end = ((viewport.bottom() - header_height) / row_height)
            .ceil()
            .max(0.0) as usize;
        let visible_rows = body_rows_start..body_rows_end.min(rows);
        let visible_columns = state
            .columns
            .visible(viewport.left()..viewport.right() - row_label_width);

        let page = Page::rows(viewport, row_height, header_height);
        state.record_page = if view.transposed {
            Page::columns(viewport, row_label_width, &state.columns)
        } else {
            page
        };
        let reveal = std::mem::take(&mut state.reveal_focus) && rows > 0 && columns > 0;
        if reveal {
            grid_response.request_focus();
        }
        let keyboard_event = keyboard(ui, id, view, state, options, page);
        if let Some(point) = match_point
            .or(keyboard_event.scroll_to)
            .or(reveal.then_some(focus))
        {
            let rect = cell_rect(
                origin,
                row_label_width,
                &state.columns.edges,
                point,
                row_height,
                header_height,
            );
            ui.scroll_to_rect_animation(
                Rect::from_min_max(rect.min - vec2(row_label_width, header_height), rect.max),
                None,
                egui::style::ScrollAnimation::none(),
            );
        }
        event = keyboard_event.event;

        state.capture_press(ui, Rect::from_min_max(header_origin, body_clip.max));
        // On release, finish_drag also handles a press and release in one paint.
        if ui.input(|i| i.pointer.primary_down()) {
            state.extend_drag(ui, view, body_clip, viewport.min.to_vec2(), row_height);
        }
        let selected = state.selection.area(view);
        grid_response.widget_info(|| {
            let point = state.selection.focus;
            let label = if let Some(cell) = view.cell(point.row, point.column) {
                let preview: String = cell.text().chars().take(120).collect();
                format!(
                    "Query results, row {}, {}: {preview}",
                    point.row + 1,
                    view.header(point.column)
                )
            } else {
                "Query results".into()
            };
            egui::WidgetInfo::labeled(egui::Role::Grid, true, label)
        });

        let previous_clip = ui.clip_rect();
        ui.set_clip_rect(previous_clip.intersect(body_clip));
        // A single backing rectangle shows through the one-pixel gaps, even
        // across a blue selection. Only visible cells need to be painted.
        let gap = if let Some(ink) = grid_lines(appearance, ui.visuals().dark_mode) {
            let data = Rect::from_min_size(
                origin + vec2(row_label_width, header_height),
                vec2(body_width, body_height),
            );
            if data.intersects(body_clip) {
                ui.painter()
                    .rect_filled(data.intersect(body_clip), 0.0, ink);
            }
            Vec2::splat(1.0 / ui.ctx().pixels_per_point())
        } else {
            Vec2::ZERO
        };
        for row in visible_rows.clone() {
            for column in visible_columns.clone() {
                let point = Point { row, column };
                let rect = cell_rect(
                    origin,
                    row_label_width,
                    &state.columns.edges,
                    point,
                    row_height,
                    header_height,
                );
                let Some(cell) = view.cell(row, column) else {
                    continue;
                };
                let selected_here = state.selection.includes_cell(view, point);
                paint_cell(
                    ui,
                    Rect::from_min_max(rect.min, rect.max - gap),
                    cell,
                    if view.transposed { column } else { row },
                    (
                        selected_here,
                        state.selection.focus == point && selected_here,
                        state.search.matches(cell),
                    ),
                    &state.settings,
                    &view.metadata(row, column).data_type,
                );
                let response =
                    ui.interact(rect, id.with((row, column)), Sense::CLICK | Sense::DRAG);
                response.widget_info(|| {
                    let preview: String = cell.text().chars().take(120).collect();
                    egui::WidgetInfo::selected(
                        egui::Role::GridCell,
                        true,
                        selected_here,
                        format!("Row {}, {}: {preview}", row + 1, view.header(column)),
                    )
                });
                handle_cell(ui, id, view, state, options, &mut event, (point, response));
            }
        }
        ui.set_clip_rect(previous_clip);

        let column_clip = Rect::from_min_max(
            header_origin + vec2(row_label_width, 0.0),
            pos2(body_clip.right(), header_origin.y + header_height),
        );
        ui.set_clip_rect(previous_clip.intersect(column_clip));
        for column in visible_columns {
            let rect = Rect::from_min_max(
                pos2(
                    origin.x + row_label_width + state.columns.edges[column],
                    header_origin.y,
                ),
                pos2(
                    origin.x + row_label_width + state.columns.edges[column + 1],
                    header_origin.y + header_height,
                ),
            );
            let name = if state.settings.export.lowercase {
                std::borrow::Cow::Owned(view.header(column).to_lowercase())
            } else {
                view.header(column)
            };
            let descending = if view.transposed {
                None
            } else {
                sort_descending(state, column)
            };
            let selected_here = selected.columns.contains(&column)
                && (!view.transposed || state.selection.includes_record(column));
            paint_header(
                ui,
                rect,
                &name,
                false,
                selected_here,
                descending,
                appearance,
            );
            let hit = ui.interact(
                rect.shrink2(vec2(3.0, 0.0)),
                id.with(("column", column)),
                Sense::click_and_drag(),
            );
            hit.widget_info(|| {
                let label = match descending {
                    Some(false) => format!("{name}, sorted ascending").into(),
                    Some(true) => format!("{name}, sorted descending").into(),
                    None => name.clone(),
                };
                egui::WidgetInfo::labeled(egui::Role::ColumnHeader, true, label.as_ref())
            });
            let area = GridArea {
                rows: 0..rows,
                columns: column..column + 1,
            };
            if hit.clicked() || (!view.transposed && rows == 0 && hit.secondary_clicked()) {
                ui.memory_mut(|memory| memory.request_focus(id));
                select_header(ui, view, state, &area, view.transposed.then_some(column));
            }
            if hit.drag_started() {
                if view.transposed {
                    if state.start_record_drag(ui, view, column) {
                        grid_response.request_focus();
                    } else {
                        drag_grid(ui, view, &area, options, &mut event);
                    }
                } else {
                    DragAndDrop::set_payload(ui.ctx(), GridDrop(view.column_list(&area)));
                }
            }
            if !view.transposed && field_header(hit, view, &area, state, column, &mut sort) {
                event = Some(GridEvent::InsertColumn(view.header(column).into_owned()));
            }
            let handle = Rect::from_min_max(
                pos2(rect.right() - 3.0, rect.top()),
                pos2(rect.right() + 3.0, rect.bottom()),
            );
            let resize = ui
                .interact(handle, id.with(("resize", column)), Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal)
                .on_hover_text("Double-click to fit this column");
            if resize.double_clicked() {
                let sample = if state.fit_data() == Some(false) {
                    0
                } else {
                    rows
                };
                resize_to = Some((column, state.fitted_width(ui, view, column, sample)));
            }
            if resize.drag_started() {
                state.columns.resize = Some((column, state.columns.widths[column]));
            }
            if resize.dragged()
                && let Some((index, start)) = state.columns.resize
            {
                resize_to = Some((
                    index,
                    (start + resize.total_drag_delta().unwrap_or_default().x)
                        .clamp(MIN_COLUMN, MAX_COLUMN),
                ));
            }
            if resize.drag_stopped() {
                state.columns.resize = None;
            }
        }
        ui.set_clip_rect(previous_clip);

        let row_clip = Rect::from_min_max(
            header_origin + vec2(0.0, header_height),
            pos2(header_origin.x + row_label_width, body_clip.bottom()),
        );
        ui.set_clip_rect(previous_clip.intersect(row_clip));
        for row in visible_rows {
            let left = header_origin.x;
            let y = origin.y + header_height + row as f32 * row_height;
            let rect = Rect::from_min_size(pos2(left, y), vec2(row_label_width, row_height));
            let name = if state.settings.export.lowercase {
                std::borrow::Cow::Owned(view.row_label(row).to_lowercase())
            } else {
                view.row_label(row)
            };
            let descending = if view.transposed {
                sort_descending(state, row)
            } else {
                None
            };
            let selected_here = selected.rows.contains(&row)
                && (view.transposed || state.selection.includes_record(row));
            paint_header(
                ui,
                rect,
                &name,
                !view.transposed,
                selected_here,
                descending,
                appearance,
            );
            let hit = ui.interact(rect, id.with(("row", row)), Sense::click_and_drag());
            let area = GridArea {
                rows: row..row + 1,
                columns: 0..columns,
            };
            if hit.clicked() || (view.transposed && columns == 0 && hit.secondary_clicked()) {
                ui.memory_mut(|memory| memory.request_focus(id));
                select_header(ui, view, state, &area, (!view.transposed).then_some(row));
            }
            if hit.drag_started() {
                if view.transposed {
                    DragAndDrop::set_payload(ui.ctx(), GridDrop(view.column_list(&area)));
                } else if state.start_record_drag(ui, view, row) {
                    grid_response.request_focus();
                } else {
                    drag_grid(ui, view, &area, options, &mut event);
                }
            }
            if view.transposed && field_header(hit, view, &area, state, row, &mut sort) {
                event = Some(GridEvent::InsertColumn(view.row_label(row).into_owned()));
            }
        }
        ui.set_clip_rect(previous_clip);

        let corner = Rect::from_min_size(header_origin, vec2(row_label_width, header_height));
        paint_header(
            ui,
            corner,
            if view.transposed { "Column" } else { "" },
            false,
            false,
            None,
            appearance,
        );
        let hit = ui
            .interact(corner, id.with("corner"), Sense::click_and_drag())
            .on_hover_text("Select All • Drag column names into the worksheet");
        if hit.clicked() {
            ui.memory_mut(|memory| memory.request_focus(id));
            state.select_all(view);
        }
        if hit.drag_started() {
            DragAndDrop::set_payload(ui.ctx(), GridDrop(view.column_list(&view.area())));
        }
        if ui.input(|i| i.pointer.primary_released()) {
            if state.finish_drag(ui, view, body_clip, viewport.min.to_vec2(), row_height) {
                grid_response.request_focus();
                ui.ctx().request_repaint();
            }
            state.selecting = None;
            state.drag_offset = None;
            state.drag_press = None;
        }
    });
    if let Some((column, width)) = resize_to {
        if state.settings.remember_width && !view.transposed {
            if state.widths.len() >= 1024 {
                state.widths.clear();
            }
            state
                .widths
                .insert(view.grid.columns[column].name.clone(), width);
        }
        state.columns.widths[column] = width;
        state.columns.update_edges();
        ui.ctx().request_repaint();
    }
    if let Some(change) = sort {
        state.set_sort(view, change);
        ui.ctx().request_repaint();
    }
    show_drag_preview(ui, id);
    if state.show_value && focus != state.selection.focus {
        ui.ctx().request_repaint();
    }
    event.or(value_event)
}

fn select_header(
    ui: &Ui,
    view: GridView<'_>,
    state: &mut GridState,
    area: &GridArea,
    record: Option<usize>,
) {
    if let Some(record) = record
        && ui.input(|input| input.modifiers.command || input.modifiers.ctrl)
    {
        state
            .selection
            .toggle_record(view, record, state.selection_explicit);
    } else if ui.input(|input| input.modifiers.shift) {
        let row_header = record.is_some() != view.transposed;
        state.selection.extend_header(area, row_header);
    } else {
        state.selection.set(area);
    }
    state.selection_explicit = true;
}

fn sort_descending(state: &GridState, column: usize) -> Option<bool> {
    state
        .sorted_rows
        .as_ref()
        .filter(|rows| rows.sort.column == column)
        .map(|rows| rows.sort.descending)
}

fn sort_menu(
    ui: &mut Ui,
    state: &GridState,
    column: usize,
    change: &mut Option<Option<SortColumn>>,
) {
    ui.separator();
    for (label, descending) in [("Sort Ascending", false), ("Sort Descending", true)] {
        let sort = SortColumn { column, descending };
        let selected = state
            .sorted_rows
            .as_ref()
            .is_some_and(|rows| rows.sort == sort);
        if ui.selectable_label(selected, label).clicked() {
            *change = Some(Some(sort));
            ui.close();
        }
    }
    if ui
        .add_enabled(
            state.sorted_rows.is_some(),
            egui::Button::new("Restore Fetch Order"),
        )
        .clicked()
    {
        *change = Some(None);
        ui.close();
    }
}

fn cell_rect(
    origin: Pos2,
    gutter: f32,
    edges: &[f32],
    point: Point,
    row_height: f32,
    header_height: f32,
) -> Rect {
    let y = origin.y + header_height + point.row as f32 * row_height;
    Rect::from_min_max(
        pos2(origin.x + gutter + edges[point.column], y),
        pos2(origin.x + gutter + edges[point.column + 1], y + row_height),
    )
}

fn grid_lines(style: Appearance, dark: bool) -> Option<Color32> {
    match style.lines {
        Some([r, g, b]) => Some(Color32::from_rgb(r, g, b)),
        None if !dark
            && style.background.is_none()
            && style.alternate.is_none()
            && style.selected.is_none() =>
        {
            Some(crate::ui::theme::CONTROL)
        }
        None => None,
    }
}

fn paint_cell(
    ui: &Ui,
    rect: Rect,
    cell: &Cell,
    row: usize,
    (selected, focused, found): (bool, bool, bool),
    prefs: &GridSettings,
    kind: &str,
) {
    let style = prefs.appearance[0];
    let visuals = ui.visuals();
    let painter = ui.painter().with_clip_rect(rect.shrink2(vec2(2.0, 0.0)));
    let classic_selection = selected && !visuals.dark_mode;
    let background = if classic_selection {
        crate::ui::theme::HIGHLIGHT
    } else if selected {
        visuals.selection.bg_fill
    } else if found && visuals.dark_mode {
        Color32::from_rgb(90, 73, 20)
    } else if found {
        Color32::from_rgb(255, 238, 145)
    } else if row.is_multiple_of(2) {
        visuals.extreme_bg_color
    } else {
        visuals.faint_bg_color
    };
    let background = if selected {
        color(style.selected, background)
    } else if found {
        background
    } else if row.is_multiple_of(2) {
        color(style.background, background)
    } else {
        color(style.alternate.or(style.background), background)
    };
    ui.painter().rect_filled(rect, 0.0, background);
    if focused {
        ui.painter().rect_stroke(
            rect.shrink(0.5),
            0.0,
            visuals.selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    let (position, align) = if matches!(cell, Cell::Number(_)) {
        (rect.right_center() - vec2(4.0, 0.0), Align2::RIGHT_CENTER)
    } else {
        (rect.left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER)
    };
    let ink = match cell {
        _ if classic_selection => Color32::WHITE,
        Cell::Null => visuals.weak_text_color(),
        Cell::Unsupported(_) => Color32::from_rgb(171, 88, 41),
        _ => visuals.text_color(),
    };
    let ink = if selected {
        color(style.selected_text, ink)
    } else if matches!(cell, Cell::Null) {
        color(style.null, ink)
    } else if found {
        if visuals.dark_mode {
            Color32::WHITE
        } else {
            Color32::BLACK
        }
    } else {
        color(style.foreground, ink)
    };
    let value = format::display(prefs, cell, kind);
    if style.italic || style.underline {
        let galley = egui::WidgetText::from(style.text(&value, ink)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        painter.galley(align.anchor_size(position, galley.size()).min, galley, ink);
    } else {
        painter.text(position, align, value.as_ref(), style.font(), ink);
    }
}

fn paint_header(
    ui: &Ui,
    rect: Rect,
    text: &str,
    right_aligned: bool,
    selected: bool,
    descending: Option<bool>,
    style: Appearance,
) {
    let visuals = ui.visuals();
    let ink = color(style.header_text, visuals.text_color());
    let painter = ui.painter();
    if !visuals.dark_mode && style.header.is_none() {
        // OpenGrid's fixed cells keep the button face and invert their bevel
        // on selection. Reserve the blue highlight for the data itself.
        let light = Stroke::new(1.0, Color32::WHITE);
        let shadow = Stroke::new(1.0, Color32::from_gray(160));
        let (top, bottom) = if selected {
            (shadow, light)
        } else {
            (light, shadow)
        };
        painter.rect_filled(rect, 0.0, crate::ui::theme::CONTROL);
        let edge = rect.shrink(0.5);
        painter.hline(edge.x_range(), edge.top(), top);
        painter.vline(edge.left(), edge.y_range(), top);
        painter.hline(edge.x_range(), edge.bottom(), bottom);
        painter.vline(edge.right(), edge.y_range(), bottom);
    } else {
        let bg = if selected {
            visuals.selection.bg_fill
        } else {
            color(style.header, visuals.widgets.inactive.bg_fill)
        };
        let stroke = Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
        painter.rect_filled(rect, 0.0, bg);
        painter.vline(rect.right(), rect.y_range(), stroke);
        painter.hline(rect.x_range(), rect.bottom(), stroke);
    }
    let (pos, align) = if right_aligned {
        (rect.right_center() - vec2(4.0, 0.0), Align2::RIGHT_CENTER)
    } else {
        (rect.left_center() + vec2(5.0, 0.0), Align2::LEFT_CENTER)
    };
    let mut text_rect = rect.shrink2(vec2(3.0, 0.0));
    if let Some(descending) = descending {
        let center = rect.right_center() - vec2(10.0, 0.0);
        paint_sort_indicator(ui.painter(), center, descending, visuals.text_color());
        text_rect.max.x = center.x - 6.0;
    }
    let galley = egui::WidgetText::from(style.text(text, ink)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (text_rect.width() - 4.0).max(1.0),
        egui::TextStyle::Body,
    );
    let start = align.anchor_size(pos, galley.size()).min;
    ui.painter()
        .with_clip_rect(text_rect)
        .galley(start, galley, visuals.text_color());
}

fn font_width(ui: &Ui, face: Appearance, value: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(value.to_owned(), face.font(), Color32::WHITE)
        .size()
        .x
}

fn drag_format(ui: &Ui) -> GridFormat {
    let modifiers = ui.input(|input| input.modifiers);
    match (modifiers.shift, modifiers.ctrl || modifiers.command) {
        (false, false) => GridFormat::PlainText,
        (true, false) => GridFormat::SqlValues,
        (false, true) => GridFormat::SqlExpression,
        (true, true) => GridFormat::SqlInList,
    }
}

fn drag_grid(
    ui: &Ui,
    view: GridView<'_>,
    area: &GridArea,
    options: OutputOptions,
    event: &mut Option<GridEvent>,
) {
    drag_result(
        ui,
        view.export(area, drag_format(ui), options.headers),
        event,
    );
}

fn drag_result(ui: &Ui, result: io::Result<String>, event: &mut Option<GridEvent>) {
    match result {
        Ok(data) => DragAndDrop::set_payload(ui.ctx(), GridDrop(data)),
        Err(error) => *event = Some(GridEvent::Error(error.to_string())),
    }
}

fn show_drag_preview(ui: &Ui, id: Id) {
    if !ui.input(|input| input.pointer.primary_down()) {
        return;
    }
    let Some(payload) = DragAndDrop::payload::<GridDrop>(ui.ctx()) else {
        return;
    };
    if payload.0.is_empty() {
        return;
    }
    let preview = drag_preview(&payload.0);
    egui::Tooltip::always_open(
        ui.ctx().clone(),
        ui.layer_id(),
        id.with("drag-preview"),
        egui::PopupAnchor::Pointer,
    )
    .gap(12.0)
    .accessible_name("Text to insert")
    .show(|ui| {
        ui.monospace(preview);
    });
}

fn drag_preview(text: &str) -> std::borrow::Cow<'_, str> {
    let byte_limit = text.floor_char_boundary(text.len().min(DRAG_PREVIEW_BYTES));
    let prefix = &text[..byte_limit];
    let end = prefix
        .match_indices('\n')
        .nth(DRAG_PREVIEW_LINES - 1)
        .map_or(prefix.len(), |(offset, _)| offset);
    let preview = text[..end].trim_end_matches('\r');
    if matches!(&text[end..], "" | "\n" | "\r" | "\r\n") {
        std::borrow::Cow::Borrowed(preview)
    } else {
        std::borrow::Cow::Owned(format!("{preview}…"))
    }
}

fn handle_cell(
    ui: &Ui,
    id: Id,
    view: GridView<'_>,
    state: &mut GridState,
    options: OutputOptions,
    event: &mut Option<GridEvent>,
    cell: (Point, Response),
) {
    let (point, hit) = cell;
    let modifiers = ui.input(|input| input.modifiers);
    let inside = state.selection.includes_cell(view, point);
    let popup = || cell_popup(view, point);
    if hit.clicked() {
        ui.memory_mut(|memory| memory.request_focus(id));
        if modifiers.ctrl || modifiers.command {
            state
                .selection
                .toggle_cell(view, point, state.selection_explicit);
        } else {
            state.selection.select(point, modifiers.shift);
        }
        state.selection_explicit = true;
    }
    if hit.double_clicked() || hit.middle_clicked() || (hit.clicked() && modifiers.alt) {
        *event = popup();
    }
    if hit.secondary_clicked() {
        ui.memory_mut(|memory| memory.request_focus(id));
        if !inside {
            state.selection.select(point, false);
            state.selection_explicit = true;
        }
    }
    if hit.drag_started() {
        ui.memory_mut(|memory| memory.request_focus(id));
        let area = state.selection.area(view);
        let multiple = area.rows.len() > 1 || area.columns.len() > 1;
        if inside && state.selection_explicit && (multiple || modifiers.alt) && !modifiers.shift {
            let request = state.request(
                view,
                Transfer::Copy,
                drag_format(ui),
                options.headers,
                false,
                false,
            );
            drag_result(ui, request.render(view.grid), event);
        } else {
            state.selection.select(point, modifiers.shift);
            state.selection_explicit = true;
            state.selecting = Some(drag::Drag::Cells);
            ui.ctx().request_repaint();
        }
    }
    hit.context_menu(|ui| {
        if ui.button("Popup Viewer").clicked() {
            *event = popup();
            ui.close();
        }
        ui.separator();
        if let Some(request) = output_menu(ui, view, state, options) {
            *event = Some(GridEvent::Output(Box::new(request)));
        }
        if ui.button("Copy/Export Options…").clicked() {
            *event = Some(GridEvent::FormatOptions);
            ui.close();
        }
        if ui.button("Select All").clicked() {
            state.select_all(view);
            ui.close();
        }
        if ui.button("Find in Grid…").clicked() {
            state.open_search();
            ui.close();
        }
    });
}

fn field_header(
    hit: Response,
    view: GridView<'_>,
    area: &GridArea,
    state: &GridState,
    field: usize,
    sort: &mut Option<Option<SortColumn>>,
) -> bool {
    let mut insert = hit.double_clicked() && hit.ctx.input(|input| input.modifiers.ctrl);
    hit.context_menu(|ui| {
        if ui
            .button("Insert at Cursor")
            .on_hover_text("Ctrl+double-click a field name")
            .clicked()
        {
            insert = true;
            ui.close();
        }
        headers_menu(ui, view, || view.column_list(area));
        sort_menu(ui, state, field, sort);
    });
    hit.on_hover_ui(|ui| {
        let column = &view.grid.columns[field];
        ui.strong(&column.name);
        ui.label(&column.data_type);
    });
    insert
}

fn headers_menu(ui: &mut Ui, view: GridView<'_>, selected: impl FnOnce() -> String) {
    if ui.button("Copy Column Header").clicked() {
        ui.ctx().copy_text(selected());
        ui.close();
    }
    if ui.button("Copy All Column Headers").clicked() {
        ui.ctx().copy_text(view.column_list(&view.area()));
        ui.close();
    }
}

fn preview_value(cell: &Cell) -> String {
    if *cell == Cell::Null {
        "<null>".into()
    } else {
        cell.text().into()
    }
}

fn cell_popup(view: GridView<'_>, point: Point) -> Option<GridEvent> {
    let cell = view.cell(point.row, point.column)?;
    let title = view.metadata(point.row, point.column).name.clone();
    Some(match cell {
        Cell::DeferredLob(lob) if lob.preview().is_none() => {
            GridEvent::DeferredCell(title, lob.id())
        }
        _ => GridEvent::Cell(title, preview_value(cell)),
    })
}

pub(super) fn output_menu(
    ui: &mut Ui,
    view: GridView<'_>,
    state: &GridState,
    options: OutputOptions,
) -> Option<OutputRequest> {
    let mut request = None;
    let selected = state.selection.area(view);
    let has_data = !selected.rows.is_empty() && !selected.columns.is_empty();
    let menu = |ui: &mut Ui, operation: Transfer, scope| {
        let choose_format =
            matches!(operation, Transfer::ExportAndOpen) || ui.input(|input| input.modifiers.shift);
        state.request_scope(view, operation, options, scope, choose_format)
    };
    if ui
        .add_enabled(has_data, egui::Button::new("Copy"))
        .clicked()
    {
        request = Some(menu(ui, Transfer::Copy, Scope::Selection));
        ui.close();
    }
    headers_menu(ui, view, || state.selected_headers(view));
    ui.add_enabled_ui(has_data, |ui| {
        ui.menu_button("Copy As", |ui| {
            if ui.button("Copy with Options…").clicked() {
                request = Some(state.copy_as(view, options));
                ui.close();
            }
            ui.separator();
            for format in GridFormat::ALL {
                if ui.button(format.label()).clicked() {
                    request = Some(state.request(
                        view,
                        Transfer::Copy,
                        format,
                        options.headers,
                        false,
                        false,
                    ));
                    ui.close();
                }
            }
        });
    });
    if ui
        .add_enabled(has_data, egui::Button::new("Copy Row"))
        .clicked()
    {
        request = Some(menu(ui, Transfer::Copy, Scope::Rows));
        ui.close();
    }
    if ui
        .add_enabled(has_data, egui::Button::new("Copy Column"))
        .clicked()
    {
        request = Some(menu(ui, Transfer::Copy, Scope::Columns));
        ui.close();
    }
    if ui
        .add_enabled(has_data, egui::Button::new("Copy All"))
        .clicked()
    {
        request = Some(menu(ui, Transfer::Copy, Scope::All));
        ui.close();
    }
    ui.separator();
    for (label, operation, scope) in [
        ("Open in Editor", Transfer::Open, Scope::Selection),
        ("Export…", Transfer::Export, Scope::Selection),
        (
            "Export and Shell Open…",
            Transfer::ExportAndOpen,
            Scope::Selection,
        ),
    ] {
        if ui.add_enabled(has_data, egui::Button::new(label)).clicked() {
            request = Some(menu(ui, operation, scope));
            ui.close();
        }
    }
    request
}

#[derive(Default)]
struct KeyboardEvent {
    scroll_to: Option<Point>,
    event: Option<GridEvent>,
}

fn keyboard(
    ui: &mut Ui,
    id: Id,
    view: GridView<'_>,
    state: &mut GridState,
    options: OutputOptions,
    page: Page,
) -> KeyboardEvent {
    let (rows, columns) = view.size();
    if rows == 0 || columns == 0 || !ui.memory(|memory| memory.has_focus(id)) {
        return KeyboardEvent::default();
    }
    ui.memory_mut(|memory| {
        memory.set_focus_lock_filter(
            id,
            egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            },
        );
    });
    ui.input_mut(|input| {
        let modifiers = input.modifiers;
        if input.consume_key(Modifiers::NONE, Key::Enter) {
            return KeyboardEvent {
                event: cell_popup(view, state.selection.focus),
                scroll_to: None,
            };
        }
        if input.consume_key(Modifiers::COMMAND, Key::A) {
            state.select_all(view);
            return KeyboardEvent::default();
        }
        let copy = input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Copy))
            || ((modifiers.ctrl || modifiers.command) && input.consume_key(modifiers, Key::C));
        if copy {
            return KeyboardEvent {
                event: Some(GridEvent::Output(
                    state
                        .request(
                            view,
                            Transfer::Copy,
                            options.format,
                            options.headers,
                            false,
                            modifiers.shift,
                        )
                        .into(),
                )),
                scroll_to: None,
            };
        }
        let mut point = state.selection.focus;
        for key in [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::PageUp,
            Key::PageDown,
            Key::Home,
            Key::End,
        ] {
            if !input.consume_key(modifiers, key) {
                continue;
            }
            match key {
                Key::ArrowUp => point.row = point.row.saturating_sub(1),
                Key::ArrowDown => point.row = (point.row + 1).min(rows - 1),
                Key::ArrowLeft if state.settings.wrap && point.column == 0 && point.row > 0 => {
                    point.row -= 1;
                    point.column = columns - 1;
                }
                Key::ArrowRight
                    if state.settings.wrap
                        && point.column + 1 == columns
                        && point.row + 1 < rows =>
                {
                    point.row += 1;
                    point.column = 0;
                }
                Key::ArrowLeft => point.column = point.column.saturating_sub(1),
                Key::ArrowRight => point.column = (point.column + 1).min(columns - 1),
                Key::PageUp => point.row = page.target(RecordMove::PageUp, point.row, rows),
                Key::PageDown => point.row = page.target(RecordMove::PageDown, point.row, rows),
                Key::Home => {
                    if modifiers.command || modifiers.ctrl {
                        point.row = 0;
                    } else {
                        point.column = 0;
                    }
                }
                Key::End => {
                    if modifiers.command || modifiers.ctrl {
                        point.row = rows - 1;
                    } else {
                        point.column = columns - 1;
                    }
                }
                _ => {}
            }
            state.selection.select(point, modifiers.shift);
            state.selection_explicit = true;
            return KeyboardEvent {
                scroll_to: Some(point),
                event: None,
            };
        }
        KeyboardEvent::default()
    })
}

#[cfg(test)]
mod tests;
