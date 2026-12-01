use std::ops::Range;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, DragAndDrop, Id, Key, Modifiers, Pos2, Rect, Response,
    Sense, Stroke, Ui, Vec2, pos2, vec2,
};

use crate::oracle::{Cell, GridArea, GridFormat, GridView};

use super::{GridDrop, grid_font};

const HEADER_HEIGHT: f32 = 20.0;
const ROW_HEIGHT: f32 = 19.0;
const MIN_COLUMN: f32 = 40.0;
const MAX_COLUMN: f32 = 1200.0;

#[derive(Clone, Copy)]
pub(super) enum Transfer {
    Copy,
    Open,
    Export,
}

impl Transfer {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Open => "Open in Editor",
            Self::Export => "Export",
        }
    }
}

pub(super) struct OutputRequest {
    pub operation: Transfer,
    pub format: GridFormat,
    pub headers: bool,
    pub area: GridArea,
    pub choose_format: bool,
}

pub(super) enum GridEvent {
    Output(OutputRequest),
    Cell(String, String),
    Error(String),
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
struct Point {
    row: usize,
    column: usize,
}

#[derive(Default)]
struct Selection {
    anchor: Point,
    focus: Point,
}

impl Selection {
    fn select(&mut self, point: Point, extend: bool) {
        if !extend {
            self.anchor = point;
        }
        self.focus = point;
    }

    fn set(&mut self, area: &GridArea) {
        if !area.rows.is_empty() {
            self.anchor.row = area.rows.start;
            self.focus.row = area.rows.end - 1;
        }
        if !area.columns.is_empty() {
            self.anchor.column = area.columns.start;
            self.focus.column = area.columns.end - 1;
        }
    }

    fn area(&self, view: GridView<'_>) -> GridArea {
        let (rows, columns) = view.size();
        let range =
            |a: usize, b: usize, len: usize| a.min(b).min(len)..a.max(b).saturating_add(1).min(len);
        GridArea {
            rows: range(self.anchor.row, self.focus.row, rows),
            columns: range(self.anchor.column, self.focus.column, columns),
        }
    }
}

#[derive(Default)]
struct Columns {
    edges: Vec<f32>,
    widths: Vec<f32>,
    resize: Option<(usize, f32)>,
}

impl Columns {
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
    selection: Selection,
    selecting: bool,
    selection_explicit: bool,
    reset_scroll: bool,
    columns: Columns,
}

impl GridState {
    pub(super) fn reset_view(&mut self) {
        self.selection = Selection::default();
        self.columns = Columns::default();
        self.selecting = false;
        self.selection_explicit = false;
        self.reset_scroll = true;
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
        let selection = self.selection.area(view);
        // A single active cell is the default state. File and editor output use
        // the entire result in that case, matching the original worksheet.
        let single = selection.rows.len() == 1 && selection.columns.len() == 1;
        let area = if all || (single && !matches!(operation, Transfer::Copy)) {
            view.area()
        } else {
            selection
        };
        OutputRequest {
            operation,
            format,
            headers,
            area,
            choose_format,
        }
    }

    pub(super) fn select_all(&mut self, view: GridView<'_>) {
        self.selection.set(&view.area());
        self.selection_explicit = true;
    }

    pub(super) fn selected_headers(&self, view: GridView<'_>) -> String {
        view.column_list(&self.selection.area(view))
    }

    pub(super) fn fit_columns(&mut self, ui: &Ui, view: GridView<'_>, include_data: bool) {
        self.columns.layout(view);
        let (rows, columns) = view.size();
        for col in 0..columns {
            let header = view.header(col);
            let mut widest = font_width(ui, &header);
            if include_data && widest < MAX_COLUMN {
                for row in 0..rows {
                    if let Some(cell) = view.cell(row, col) {
                        widest = widest.max(font_width(ui, preview(cell)));
                        if widest >= MAX_COLUMN {
                            break;
                        }
                    }
                }
            }
            self.columns.widths[col] = (widest + 14.0).clamp(MIN_COLUMN, MAX_COLUMN);
        }
        self.columns.update_edges();
    }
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
    let (rows, columns) = view.size();
    state.columns.layout(view);
    let height = ui.available_height();
    let row_label_width = if view.transposed { 134.0 } else { 45.0 };
    let body_height = rows as f32 * ROW_HEIGHT;
    let body_width = state.columns.edges.last().copied().unwrap_or_default();
    let mut event = None;
    let mut resize_to = None;
    let mut scroll = egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false])
        .max_height(height)
        .content_margin(0);
    if std::mem::take(&mut state.reset_scroll) {
        scroll = scroll.scroll_offset(Vec2::ZERO);
    }
    scroll.show_viewport(ui, |ui, viewport| {
        let origin = ui.cursor().min;
        ui.set_min_size(vec2(
            row_label_width + body_width,
            HEADER_HEIGHT + body_height,
        ));
        ui.interact(
            Rect::from_min_size(origin, Vec2::ZERO),
            id,
            Sense::focusable_noninteractive(),
        );
        let header_origin = origin + viewport.min.to_vec2();
        let body_clip = Rect::from_min_max(
            header_origin + vec2(row_label_width, HEADER_HEIGHT),
            origin + viewport.max.to_vec2(),
        );
        let body_rows_start = (viewport.top() / ROW_HEIGHT).floor() as usize;
        let body_rows_end = ((viewport.bottom() - HEADER_HEIGHT) / ROW_HEIGHT)
            .ceil()
            .max(0.0) as usize;
        let visible_rows = body_rows_start..body_rows_end.min(rows);
        let visible_columns = state
            .columns
            .visible(viewport.left()..viewport.right() - row_label_width);

        let keyboard_event = keyboard(ui, id, view, state, options, visible_rows.len().max(1));
        if let Some(point) = keyboard_event.scroll_to {
            let rect = cell_rect(origin, row_label_width, &state.columns.edges, point);
            ui.scroll_to_rect(
                Rect::from_min_max(rect.min - vec2(row_label_width, HEADER_HEIGHT), rect.max),
                None,
            );
        }
        event = keyboard_event.event;

        if !ui.input(|input| input.pointer.primary_down()) {
            state.selecting = false;
        }
        if state.selecting
            && rows > 0
            && columns > 0
            && let Some(pointer) = ui.input(|input| input.pointer.interact_pos())
        {
            let hover = Pos2::new(
                pointer
                    .x
                    .clamp(body_clip.left(), body_clip.right().max(body_clip.left())),
                pointer
                    .y
                    .clamp(body_clip.top(), body_clip.bottom().max(body_clip.top())),
            );
            let row = ((hover.y - origin.y - HEADER_HEIGHT) / ROW_HEIGHT) as usize;
            let x = hover.x - origin.x - row_label_width;
            let column = state
                .columns
                .edges
                .partition_point(|&edge| edge <= x)
                .saturating_sub(1);
            state.selection.select(
                Point {
                    row: row.min(rows - 1),
                    column: column.min(columns - 1),
                },
                true,
            );
            let outside = pointer - hover;
            if outside != Vec2::ZERO {
                ui.scroll_with_delta(-outside.clamp(vec2(-22.0, -22.0), vec2(22.0, 22.0)));
                ui.ctx().request_repaint();
            }
        }
        let selected = state.selection.area(view);

        let previous_clip = ui.clip_rect();
        ui.set_clip_rect(previous_clip.intersect(body_clip));
        for row in visible_rows.clone() {
            for column in visible_columns.clone() {
                let point = Point { row, column };
                let rect = cell_rect(origin, row_label_width, &state.columns.edges, point);
                let Some(cell) = view.cell(row, column) else {
                    continue;
                };
                let selected_here =
                    selected.rows.contains(&row) && selected.columns.contains(&column);
                paint_cell(
                    ui,
                    rect,
                    cell,
                    row,
                    selected_here,
                    state.selection.focus == point,
                );
                let response = ui.interact(rect, id.with((row, column)), Sense::click_and_drag());
                handle_cell(ui, id, view, state, options, &mut event, (point, response));
            }
        }
        ui.set_clip_rect(previous_clip);

        let column_clip = Rect::from_min_max(
            header_origin + vec2(row_label_width, 0.0),
            pos2(body_clip.right(), header_origin.y + HEADER_HEIGHT),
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
                    header_origin.y + HEADER_HEIGHT,
                ),
            );
            let name = view.header(column);
            paint_header(ui, rect, &name, false, selected.columns.contains(&column));
            let hit = ui.interact(
                rect.shrink2(vec2(3.0, 0.0)),
                id.with(("column", column)),
                Sense::click_and_drag(),
            );
            let area = GridArea {
                rows: 0..rows,
                columns: column..column + 1,
            };
            if hit.clicked() || (!view.transposed && hit.secondary_clicked()) {
                ui.memory_mut(|memory| memory.request_focus(id));
                state.selection.set(&area);
                state.selection_explicit = true;
            }
            if hit.drag_started() {
                if view.transposed {
                    drag_grid(ui, view, &area, options, &mut event);
                } else {
                    DragAndDrop::set_payload(ui.ctx(), GridDrop(view.column_list(&area)));
                }
            }
            if !view.transposed {
                hit.context_menu(|ui| headers_menu(ui, view, state));
                hit.on_hover_text(&view.grid.columns[column].data_type);
            }
            let handle = Rect::from_min_max(pos2(rect.right() - 3.0, rect.top()), rect.max);
            let resize = ui
                .interact(handle, id.with(("resize", column)), Sense::drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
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
            header_origin + vec2(0.0, HEADER_HEIGHT),
            pos2(header_origin.x + row_label_width, body_clip.bottom()),
        );
        ui.set_clip_rect(previous_clip.intersect(row_clip));
        for row in visible_rows {
            let left = header_origin.x;
            let y = origin.y + HEADER_HEIGHT + row as f32 * ROW_HEIGHT;
            let rect = Rect::from_min_size(pos2(left, y), vec2(row_label_width, ROW_HEIGHT));
            paint_header(
                ui,
                rect,
                &view.row_label(row),
                !view.transposed,
                selected.rows.contains(&row),
            );
            let hit = ui.interact(rect, id.with(("row", row)), Sense::click_and_drag());
            let area = GridArea {
                rows: row..row + 1,
                columns: 0..columns,
            };
            if hit.clicked() || (view.transposed && hit.secondary_clicked()) {
                ui.memory_mut(|memory| memory.request_focus(id));
                state.selection.set(&area);
                state.selection_explicit = true;
            }
            if view.transposed {
                hit.context_menu(|ui| headers_menu(ui, view, state));
            }
            if hit.drag_started() {
                if view.transposed {
                    DragAndDrop::set_payload(ui.ctx(), GridDrop(view.column_list(&area)));
                } else {
                    drag_grid(ui, view, &area, options, &mut event);
                }
            }
        }
        ui.set_clip_rect(previous_clip);

        let corner = Rect::from_min_size(header_origin, vec2(row_label_width, HEADER_HEIGHT));
        paint_header(
            ui,
            corner,
            if view.transposed { "Column" } else { "" },
            false,
            false,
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
    });
    if let Some((column, width)) = resize_to {
        state.columns.widths[column] = width;
        state.columns.update_edges();
    }
    event
}

fn cell_rect(origin: Pos2, gutter: f32, edges: &[f32], point: Point) -> Rect {
    let y = origin.y + HEADER_HEIGHT + point.row as f32 * ROW_HEIGHT;
    Rect::from_min_max(
        pos2(origin.x + gutter + edges[point.column], y),
        pos2(origin.x + gutter + edges[point.column + 1], y + ROW_HEIGHT),
    )
}

fn paint_cell(ui: &Ui, rect: Rect, cell: &Cell, row: usize, selected: bool, focused: bool) {
    let visuals = ui.visuals();
    let painter = ui.painter().with_clip_rect(rect.shrink2(vec2(2.0, 0.0)));
    let background = if selected {
        visuals.selection.bg_fill
    } else if row.is_multiple_of(2) {
        visuals.extreme_bg_color
    } else {
        visuals.faint_bg_color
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
    let color = match cell {
        Cell::Null => visuals.weak_text_color(),
        Cell::Unsupported(_) => Color32::from_rgb(171, 88, 41),
        _ => visuals.text_color(),
    };
    painter.text(position, align, preview(cell), grid_font(), color);
}

fn paint_header(ui: &Ui, rect: Rect, text: &str, right_aligned: bool, selected: bool) {
    let visuals = ui.visuals();
    let stroke = Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
    let bg = if selected {
        visuals.selection.bg_fill
    } else {
        visuals.widgets.inactive.bg_fill
    };
    ui.painter().rect_filled(rect, 0.0, bg);
    ui.painter()
        .line_segment([rect.right_top(), rect.right_bottom()], stroke);
    ui.painter()
        .line_segment([rect.left_bottom(), rect.right_bottom()], stroke);
    let (pos, align) = if right_aligned {
        (rect.right_center() - vec2(6.0, 0.0), Align2::RIGHT_CENTER)
    } else {
        (rect.left_center() + vec2(5.0, 0.0), Align2::LEFT_CENTER)
    };
    ui.painter()
        .with_clip_rect(rect.shrink2(vec2(3.0, 0.0)))
        .text(pos, align, text, grid_font(), visuals.text_color());
}

fn preview(cell: &Cell) -> &str {
    if *cell == Cell::Null {
        return "<null>";
    }
    let text = cell.text();
    let last = text.floor_char_boundary(text.len().min(300));
    text[..last].lines().next().unwrap_or_default()
}

fn font_width(ui: &Ui, value: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(value.to_owned(), grid_font(), Color32::WHITE)
        .size()
        .x
}

fn drag_grid(
    ui: &Ui,
    view: GridView<'_>,
    area: &GridArea,
    options: OutputOptions,
    event: &mut Option<GridEvent>,
) {
    let modifiers = ui.input(|input| input.modifiers);
    let format = match (modifiers.shift, modifiers.ctrl || modifiers.command) {
        (false, false) => GridFormat::PlainText,
        (true, false) => GridFormat::SqlValues,
        (false, true) => GridFormat::SqlExpression,
        (true, true) => GridFormat::SqlInList,
    };
    match view.export(area, format, options.headers) {
        Ok(data) => DragAndDrop::set_payload(ui.ctx(), GridDrop(data)),
        Err(error) => *event = Some(GridEvent::Error(error.to_string())),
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
    let selected = state.selection.area(view);
    let inside = selected.rows.contains(&point.row) && selected.columns.contains(&point.column);
    let popup = || {
        let cell = view.cell(point.row, point.column)?;
        Some(GridEvent::Cell(
            view.metadata(point.row, point.column).name.clone(),
            preview_value(cell),
        ))
    };
    if hit.clicked() {
        ui.memory_mut(|memory| memory.request_focus(id));
        state.selection.select(point, modifiers.shift);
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
        if inside && state.selection_explicit {
            drag_grid(ui, view, &selected, options, event);
        } else {
            state.selection.select(point, modifiers.shift);
            state.selection_explicit = true;
            state.selecting = true;
        }
    }
    hit.context_menu(|ui| {
        if ui.button("Popup Viewer").clicked() {
            *event = popup();
            ui.close();
        }
        ui.separator();
        if let Some(request) = output_menu(ui, view, state, options) {
            *event = Some(GridEvent::Output(request));
        }
        if ui.button("Select All").clicked() {
            state.select_all(view);
            ui.close();
        }
        headers_menu(ui, view, state);
    });
}

fn headers_menu(ui: &mut Ui, view: GridView<'_>, state: &GridState) {
    if ui.button("Copy Headers").clicked() {
        ui.ctx().copy_text(state.selected_headers(view));
        ui.close();
    }
    if ui.button("Copy All Headers").clicked() {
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

pub(super) fn output_menu(
    ui: &mut Ui,
    view: GridView<'_>,
    state: &GridState,
    options: OutputOptions,
) -> Option<OutputRequest> {
    let mut request = None;
    let selected = state.selection.area(view);
    let has_data = !selected.rows.is_empty() && !selected.columns.is_empty();
    let menu = |ui: &mut Ui, operation: Transfer, all: bool| {
        let choose_format = ui.input(|input| input.modifiers.shift);
        state.request(
            view,
            operation,
            options.format,
            options.headers,
            all,
            choose_format,
        )
    };
    if ui
        .add_enabled(has_data, egui::Button::new("Copy"))
        .clicked()
    {
        request = Some(menu(ui, Transfer::Copy, false));
        ui.close();
    }
    ui.add_enabled_ui(has_data, |ui| {
        ui.menu_button("Copy As", |ui| {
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
        let mut output = menu(ui, Transfer::Copy, false);
        output.area.columns = 0..view.size().1;
        request = Some(output);
        ui.close();
    }
    if ui
        .add_enabled(has_data, egui::Button::new("Copy Column"))
        .clicked()
    {
        let mut output = menu(ui, Transfer::Copy, false);
        output.area.rows = 0..view.size().0;
        request = Some(output);
        ui.close();
    }
    for (label, operation, all) in [
        ("Copy All", Transfer::Copy, true),
        ("Open in Editor", Transfer::Open, false),
        ("Export…", Transfer::Export, false),
    ] {
        if ui.add_enabled(has_data, egui::Button::new(label)).clicked() {
            request = Some(menu(ui, operation, all));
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
    page: usize,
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
                event: Some(GridEvent::Output(state.request(
                    view,
                    Transfer::Copy,
                    options.format,
                    options.headers,
                    false,
                    modifiers.shift,
                ))),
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
                Key::ArrowLeft => point.column = point.column.saturating_sub(1),
                Key::ArrowRight => point.column = (point.column + 1).min(columns - 1),
                Key::PageUp => point.row = point.row.saturating_sub(page),
                Key::PageDown => point.row = (point.row + page).min(rows - 1),
                Key::Home => {
                    point.column = 0;
                    if modifiers.command || modifiers.ctrl {
                        point.row = 0;
                    }
                }
                Key::End => {
                    point.column = columns - 1;
                    if modifiers.command || modifiers.ctrl {
                        point.row = rows - 1;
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
mod tests {
    use super::*;
    use crate::oracle::{Column, Grid};

    fn result(rows: usize) -> Grid {
        let columns = ["ID", "NAME"]
            .map(|label| Column {
                name: label.into(),
                data_type: "VARCHAR2".into(),
            })
            .to_vec();
        Grid {
            title: "Query Result".into(),
            columns,
            rows: (0..rows)
                .map(|index| vec![Cell::Number(index.to_string()), Cell::Text("row".into())])
                .collect(),
            more: None,
        }
    }

    fn ui_test_context() -> egui::Context {
        let context = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let proportional = fonts
            .families
            .get(&egui::FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        fonts.families.insert(grid_font().family, proportional);
        context.set_fonts(fonts);
        context
    }

    fn frame_input() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 320.0))),
            ..Default::default()
        }
    }

    #[test]
    fn copies_selected_and_all_headers_without_query_rows() {
        let grid = result(0);
        for transposed in [false, true] {
            let context = ui_test_context();
            let view = GridView {
                grid: &grid,
                transposed,
            };
            let mut state = GridState::default();
            let options = OutputOptions {
                format: GridFormat::PlainText,
                headers: true,
            };
            let axis = if transposed { "row" } else { "column" };
            let mut frame = |events| {
                let mut header = None;
                let input = egui::RawInput {
                    events,
                    ..frame_input()
                };
                let mut output = context.run_ui(input, |ui| {
                    show(ui, "empty-grid", view, &mut state, options);
                    let id = ui.make_persistent_id("empty-grid").with((axis, 1_usize));
                    header = context.read_response(id);
                });
                output.textures_delta.clear();
                header.expect("second header is visible")
            };
            let pos = frame(Vec::new()).rect.center();
            frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ]);
            let header = frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }]);
            assert!(header.context_menu_opened());
            assert_eq!(state.selected_headers(view), "\"NAME\"");
            state.select_all(view);
            assert_eq!(state.selected_headers(view), "\"ID\", \"NAME\"");
        }
    }

    #[test]
    fn focused_grid_extends_range_with_shift_arrow_and_copies_visual_area() {
        let context = ui_test_context();
        let grid = result(4);
        let view = GridView {
            grid: &grid,
            transposed: false,
        };
        let mut state = GridState::default();
        let options = OutputOptions {
            format: GridFormat::Tsv,
            headers: false,
        };
        let mut frame = |input, focus| {
            let mut event = None;
            let mut output = context.run_ui(input, |ui| {
                if focus {
                    let id = ui.make_persistent_id("test-grid");
                    ui.memory_mut(|memory| memory.request_focus(id));
                }
                event = show(ui, "test-grid", view, &mut state, options);
            });
            output.textures_delta.clear();
            event
        };
        frame(frame_input(), true);
        frame(frame_input(), false);
        frame(
            egui::RawInput {
                events: vec![
                    egui::Event::ModifiersChanged(Modifiers::SHIFT),
                    egui::Event::Key {
                        key: Key::ArrowDown,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::SHIFT,
                    },
                ],
                ..frame_input()
            },
            false,
        );
        let event = frame(
            egui::RawInput {
                events: vec![
                    egui::Event::ModifiersChanged(Modifiers::NONE),
                    egui::Event::Copy,
                ],
                ..frame_input()
            },
            false,
        )
        .expect("copy with focused result grid");
        let GridEvent::Output(output) = event else {
            panic!("expected copy action")
        };
        assert_eq!(
            output.area,
            GridArea {
                rows: 0..2,
                columns: 0..1
            }
        );
        assert_eq!(
            view.export(&output.area, output.format, output.headers)
                .unwrap(),
            "0\n1"
        );
    }

    #[test]
    fn transposed_paint_cost_is_bounded_by_the_viewport() {
        let context = ui_test_context();
        let grid = result(25_000);
        let mut state = GridState::default();
        let mut output = context.run_ui(frame_input(), |ui| {
            show(
                ui,
                "wide-grid",
                GridView {
                    grid: &grid,
                    transposed: true,
                },
                &mut state,
                OutputOptions {
                    format: GridFormat::PlainText,
                    headers: true,
                },
            );
        });
        output.textures_delta.clear();
        assert_eq!(state.columns.widths.len(), 25_000);
        assert!(
            output.shapes.len() < 150,
            "offscreen result values should not be painted"
        );
    }

    #[test]
    fn visible_columns_skip_thousands_of_transposed_records() {
        let mut columns = Columns {
            widths: vec![100.0; 25_000],
            ..Default::default()
        };
        columns.update_edges();
        assert_eq!(columns.visible(1_000_040.0..1_000_440.0), 10_000..10_005);
        assert_eq!(columns.visible(2_510_000.0..2_510_440.0), 25_000..25_000);
    }
}
