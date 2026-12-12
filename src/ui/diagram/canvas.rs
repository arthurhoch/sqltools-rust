use std::collections::HashMap;

use eframe::egui::{
    Align2, Color32, ColorImage, CornerRadius, FontId, Painter, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextStyle, TextureHandle, TextureOptions, Ui, Vec2,
    epaint::{CubicBezierShape, text::LayoutJob},
    pos2, vec2,
};

use crate::oracle::diagram::{Catalog, Relationship, Table};

use super::{
    Action,
    layout::{HEADER, Layout, ROW, VisibleRows},
};

pub(super) struct Camera {
    zoom: f32,
    offset: Vec2,
    framing: Option<Framing>,
    menu_table: Option<usize>,
    viewport_center: Option<Pos2>,
    grid: Option<TextureHandle>,
}

enum Framing {
    All,
    Table(Rect),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Selection {
    pub table: usize,
    pub column: Option<usize>,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            offset: Vec2::ZERO,
            framing: Some(Framing::All),
            menu_table: None,
            viewport_center: None,
            grid: None,
        }
    }
}

impl Camera {
    pub fn fit(&mut self) {
        self.framing = Some(Framing::All);
    }

    pub fn locate(&mut self, card: Rect) {
        self.framing = Some(Framing::Table(card));
    }

    pub fn keep_position(&mut self, previous: Vec2, next: Vec2) {
        self.offset += (previous - next) * self.zoom;
    }

    pub fn zoom(&mut self, factor: f32) {
        self.zoom_at(factor, Vec2::ZERO);
    }

    pub fn percent(&self) -> f32 {
        (self.zoom * 100.0).round()
    }

    fn zoom_at(&mut self, factor: f32, anchor: Vec2) {
        let next = (self.zoom * factor).clamp(self.zoom.min(0.075), 2.2);
        self.offset = anchor + (self.offset - anchor) * (next / self.zoom);
        self.zoom = next;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        catalog: &Catalog,
        layout: &Layout,
        current: Option<Selection>,
        highlighted: Option<usize>,
        menu: impl FnOnce(&mut Ui, usize) -> Option<Action>,
    ) -> Option<Action> {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let viewport = response.rect;
        let colors = Palette::new(ui);
        if viewport.width() < 2.0 || viewport.height() < 2.0 {
            return None;
        }
        painter.rect_filled(viewport, 0, colors.background);
        let previous_center = self.viewport_center.replace(viewport.center());
        if layout.size == Vec2::ZERO {
            painter.text(
                viewport.center(),
                Align2::CENTER_CENTER,
                "Select tables to show in the diagram.",
                TextStyle::Body.resolve(ui.style()),
                colors.muted,
            );
            return None;
        }
        if let Some(framing) = self.framing.take() {
            let available = (viewport.size() - Vec2::splat(68.0)).max(Vec2::splat(1.0));
            match framing {
                Framing::All => {
                    let scale = available / layout.size;
                    self.zoom = scale.x.min(scale.y).min(1.0);
                    self.offset = Vec2::ZERO;
                }
                Framing::Table(card) => {
                    self.zoom = (available.x / card.width()).clamp(0.7, 1.15);
                    let center = pos2(
                        card.center().x,
                        card.top() + card.height().min(available.y / self.zoom) * 0.5,
                    );
                    self.offset = (layout.size * 0.5 - center.to_vec2()) * self.zoom;
                }
            }
            ui.ctx().request_repaint();
        } else if let Some(previous) = previous_center.filter(|&center| center != viewport.center())
        {
            self.offset += previous - viewport.center();
            if let Some(card) = current.and_then(|current| layout.cards[current.table]) {
                let center = viewport.center()
                    + self.offset
                    + (card.center().to_vec2() - layout.size * 0.5) * self.zoom;
                let inset = (viewport.size() * 0.25).min(Vec2::splat(24.0));
                self.offset += center.clamp(viewport.min + inset, viewport.max - inset) - center;
            }
        }
        let panning = response.dragged_by(eframe::egui::PointerButton::Primary);
        if panning {
            self.offset += response.drag_delta();
            ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Grabbing);
        }
        if let Some(pointer) = response.hover_pos() {
            let (pinch, wheel) =
                ui.input(|input| (input.zoom_delta(), input.smooth_scroll_delta.y));
            if pinch != 1.0 || wheel.abs() > 0.01 {
                let factor = if pinch != 1.0 {
                    pinch
                } else {
                    (wheel * 0.0025).exp()
                };
                self.zoom_at(factor, pointer - viewport.center());
            }
        }
        let origin = viewport.center() + self.offset - layout.size * self.zoom * 0.5;
        let grid = self.grid.get_or_insert_with(|| grid_texture(ui));
        let uv = Rect::from_min_size(
            pos2(
                (viewport.left() - origin.x) / GRID_STEP,
                (viewport.top() - origin.y) / GRID_STEP,
            ) + Vec2::splat(0.5),
            viewport.size() / GRID_STEP,
        );
        painter.image(grid.id(), viewport, uv, colors.dot);
        let screen_cards: Vec<_> = layout
            .cards
            .iter()
            .enumerate()
            .map(|(index, card)| {
                card.map(|card| {
                    let rows = layout.rows[index].visible();
                    ScreenCard {
                        rect: Rect::from_min_size(
                            origin + card.min.to_vec2() * self.zoom,
                            vec2(card.width(), rows.height()) * self.zoom,
                        ),
                        rows,
                    }
                })
            })
            .collect();
        let pointer = response.hover_pos();
        let hovered = pointer.filter(|_| !panning).and_then(|point| {
            screen_cards
                .iter()
                .position(|card| card.is_some_and(|card| card.rect.contains(point)))
        });
        if response.secondary_clicked() {
            self.menu_table = hovered;
        }
        let focused = self
            .menu_table
            .filter(|_| response.context_menu_opened())
            .or(hovered)
            .or(current.map(|current| current.table));
        let emphasize = |link: &Relationship| {
            focused.is_some_and(|table| link.child == table || link.parent == table)
        };
        let links = highlighted.into_iter().map(|id| (id, 0.0)).chain(
            layout
                .drawn_relationships(focused)
                .filter(|_| highlighted.is_none())
                .map(|link| (link.id, link.lane)),
        );
        let mut connectors: Vec<_> = links
            .filter_map(|(id, lane)| {
                let link = &catalog.relationships[id];
                Some(Connector::new(
                    id,
                    link,
                    screen_cards[link.child]?,
                    screen_cards[link.parent]?,
                    lane,
                    self.zoom,
                ))
            })
            .collect();
        if self.zoom >= 0.20 {
            separate_ports(&mut connectors, self.zoom);
        }
        for connector in connectors {
            let link = &catalog.relationships[connector.id];
            let active = emphasize(link) || highlighted == Some(connector.id);
            let color = if !link.enabled {
                colors.muted
            } else if active {
                colors.accent
            } else {
                colors.link
            };
            let width = if active { 2.6 } else { 1.8 };
            connector.paint(
                &painter,
                link,
                self.zoom,
                Stroke::new((width * self.zoom).clamp(0.55, 3.0), color),
                colors.background,
            );
        }
        let style = CardStyle {
            zoom: self.zoom,
            body: TextStyle::Body.resolve(ui.style()),
            colors: &colors,
        };
        for (index, card) in screen_cards.iter().enumerate() {
            if let Some(card) = card.filter(|card| card.rect.intersects(viewport)) {
                paint_card(
                    &painter,
                    card,
                    &catalog.tables[index],
                    &style,
                    focused == Some(index),
                    current
                        .filter(|current| current.table == index)
                        .and_then(|current| current.column),
                );
            }
        }
        let mut action = None;
        response.context_menu(|ui| {
            if let Some(table) = self
                .menu_table
                .filter(|&table| layout.cards[table].is_some())
            {
                action = menu(ui, table);
            } else if ui.button("Fit selected tables").clicked() {
                action = Some(Action::Fit);
                ui.close();
            }
        });
        if !response.context_menu_opened() {
            self.menu_table = None;
        }
        if action.is_some() {
            return action;
        }
        if let Some(index) = hovered
            && let (Some(pointer), Some(card)) = (pointer, screen_cards[index])
        {
            let table = &catalog.tables[index];
            let offset = (pointer.y - card.rect.top()) / self.zoom - HEADER;
            let column = (offset >= 0.0)
                .then(|| card.rows.columns.get((offset / ROW) as usize).copied())
                .flatten();
            let summary = card.rows.hidden > 0 && offset >= card.rows.columns.len() as f32 * ROW;
            if response.double_clicked() || (response.clicked() && summary) {
                return Some(Action::Expand(index));
            }
            if response.clicked() {
                return Some(Action::Select(Selection {
                    table: index,
                    column,
                }));
            }
            ui.ctx()
                .set_cursor_icon(eframe::egui::CursorIcon::PointingHand);
            response.on_hover_ui(|ui| {
                ui.strong(&table.name);
                if let Some(column) = column {
                    let column = &table.columns[column];
                    ui.label(format!("{}  {}", column.name, column.data_type));
                }
                if summary {
                    ui.label("Click to expand all columns");
                } else {
                    ui.label("Double-click to focus and show all columns");
                }
            });
        }
        action
    }
}

#[derive(Clone, Copy)]
struct ScreenCard<'a> {
    rect: Rect,
    rows: VisibleRows<'a>,
}

impl ScreenCard<'_> {
    fn port(self, table: usize, right: bool, column: Option<usize>, zoom: f32) -> Port {
        let row = column.and_then(|column| self.rows.columns.iter().position(|&id| column == id));
        let y = self.rect.top()
            + zoom * row.map_or(HEADER * 0.5, |row| HEADER + (row as f32 + 0.5) * ROW);
        let x = if right {
            self.rect.right()
        } else {
            self.rect.left()
        };
        Port {
            slot: PortSlot { table, row, right },
            point: pos2(x, y),
            marker: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PortSlot {
    table: usize,
    row: Option<usize>,
    right: bool,
}

#[derive(Clone, Copy)]
struct Port {
    slot: PortSlot,
    point: Pos2,
    marker: bool,
}

impl Port {
    fn along(self, distance: f32) -> Pos2 {
        self.point + vec2(if self.slot.right { distance } else { -distance }, 0.0)
    }
}

struct Palette {
    background: Color32,
    dot: Color32,
    table: Color32,
    header: Color32,
    active_header: Color32,
    border: Color32,
    link: Color32,
    accent: Color32,
    text: Color32,
    muted: Color32,
    stripe: Color32,
    selected_row: Color32,
    foreign_key: Color32,
}

struct CardStyle<'a> {
    zoom: f32,
    body: FontId,
    colors: &'a Palette,
}

impl Palette {
    fn new(ui: &Ui) -> Self {
        let visuals = ui.visuals();
        let rgb = Color32::from_rgb;
        if visuals.dark_mode {
            Self {
                background: rgb(17, 24, 37),
                dot: rgb(47, 61, 81),
                table: rgb(27, 38, 57),
                header: rgb(26, 70, 126),
                active_header: rgb(31, 92, 175),
                border: rgb(96, 124, 158),
                link: rgb(105, 157, 221),
                accent: rgb(123, 190, 255),
                text: rgb(243, 248, 253),
                muted: rgb(193, 211, 228),
                stripe: rgb(31, 46, 70),
                selected_row: rgb(46, 73, 100),
                foreign_key: rgb(226, 193, 255),
            }
        } else {
            Self {
                background: rgb(238, 243, 249),
                dot: rgb(187, 201, 218),
                table: Color32::WHITE,
                header: rgb(23, 73, 130),
                active_header: rgb(23, 87, 179),
                border: rgb(93, 121, 155),
                link: rgb(53, 100, 156),
                accent: rgb(15, 79, 166),
                text: rgb(19, 34, 53),
                muted: rgb(57, 75, 101),
                stripe: rgb(242, 246, 252),
                selected_row: rgb(216, 232, 253),
                foreign_key: rgb(103, 48, 146),
            }
        }
    }
}

const GRID_STEP: f32 = 24.0;

fn grid_texture(ui: &Ui) -> TextureHandle {
    const SIZE: usize = 96;
    const SCALE: f32 = SIZE as f32 / GRID_STEP;
    let center = Vec2::splat(SIZE as f32 * 0.5 - 0.5);
    let mut image = ColorImage::filled([SIZE; 2], Color32::TRANSPARENT);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let distance = (vec2(x as f32, y as f32) - center).length();
            let coverage = (0.8 * SCALE + 0.5 - distance).clamp(0.0, 1.0);
            image[(x, y)] = Color32::from_white_alpha((coverage * 255.0).round() as u8);
        }
    }
    ui.ctx()
        .load_texture("schema-diagram-grid", image, TextureOptions::LINEAR_REPEAT)
}

struct Connector {
    id: usize,
    ports: [Port; 2],
    lane: f32,
}

impl Connector {
    fn new(
        id: usize,
        link: &Relationship,
        child: ScreenCard<'_>,
        parent: ScreenCard<'_>,
        lane: f32,
        zoom: f32,
    ) -> Self {
        let same_column = (child.rect.left() - parent.rect.left()).abs() < 0.01;
        let child_right = same_column || child.rect.left() < parent.rect.left();
        let parent_right = same_column || !child_right;
        let pair = link
            .columns
            .iter()
            .copied()
            .find(|(source, target)| {
                child.rows.columns.contains(source) && parent.rows.columns.contains(target)
            })
            .or_else(|| {
                link.columns.iter().copied().find(|(source, target)| {
                    child.rows.columns.contains(source) || parent.rows.columns.contains(target)
                })
            });
        Self {
            id,
            ports: [
                child.port(link.child, child_right, pair.map(|pair| pair.0), zoom),
                parent.port(link.parent, parent_right, pair.map(|pair| pair.1), zoom),
            ],
            lane,
        }
    }

    fn paint(
        &self,
        painter: &Painter,
        link: &Relationship,
        zoom: f32,
        stroke: Stroke,
        background: Color32,
    ) {
        let [child, parent] = self.ports;
        let scale = zoom.clamp(0.46, 1.35);
        let stub = |port: Port| {
            if zoom >= 0.36 && port.marker {
                24.0 * scale
            } else {
                4.0 * zoom
            }
        };
        let start = child.along(stub(child));
        let end = parent.along(stub(parent));
        let controls = if child.slot.right == parent.slot.right {
            let reach =
                (50.0 + 14.0 * self.lane.signum() * (1.0 + self.lane.abs()).ln()).max(30.0) * zoom;
            let loop_height = if (start.y - end.y).abs() < 1.0 {
                12.0 * zoom
            } else {
                0.0
            };
            [
                child.along(stub(child) + reach) - vec2(0.0, loop_height),
                parent.along(stub(parent) + reach) + vec2(0.0, loop_height),
            ]
        } else {
            let lane = (self.lane * 16.0 * zoom).clamp(-24.0 * zoom, 24.0 * zoom);
            let middle = (start.x + end.x) * 0.5 + lane;
            [pos2(middle, start.y), pos2(middle, end.y)]
        };
        let [first, last] = controls;
        let bounds =
            Rect::from_points(&[child.point, start, first, last, end, parent.point]).expand(12.0);
        if !bounds.intersects(painter.clip_rect()) {
            return;
        }
        painter.line_segment([child.point, start], stroke);
        painter.add(CubicBezierShape::from_points_stroke(
            [start, first, last, end],
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
        painter.line_segment([end, parent.point], stroke);
        if zoom >= 0.36 {
            if child.marker {
                paint_cardinality(
                    painter,
                    child,
                    scale,
                    true,
                    !link.child_unique,
                    stroke,
                    background,
                );
            }
            if parent.marker {
                paint_cardinality(
                    painter,
                    parent,
                    scale,
                    link.parent_optional,
                    false,
                    stroke,
                    background,
                );
            }
        }
    }
}

fn separate_ports(connectors: &mut [Connector], zoom: f32) {
    let mut usage = HashMap::<PortSlot, (usize, usize)>::new();
    for port in connectors.iter().flat_map(|connector| &connector.ports) {
        usage.entry(port.slot).or_default().0 += 1;
    }
    for port in connectors
        .iter_mut()
        .flat_map(|connector| &mut connector.ports)
    {
        let (count, index) = usage.entry(port.slot).or_default();
        if *count > 1 {
            let intervals = (*count - 1) as f32;
            let spacing = (18.0 / intervals).min(12.0) * zoom;
            port.point.y += (*index as f32 - intervals * 0.5) * spacing;
            port.marker = *count <= 3;
            *index += 1;
        }
    }
}

fn paint_cardinality(
    painter: &Painter,
    port: Port,
    scale: f32,
    optional: bool,
    many: bool,
    stroke: Stroke,
    background: Color32,
) {
    let at = |distance, height| port.along(scale * distance) + vec2(0.0, scale * height);
    if many {
        let joint = at(11.0, 0.0);
        painter.line_segment([at(2.0, -6.0), joint], stroke);
        painter.line_segment([at(2.0, 6.0), joint], stroke);
    } else {
        painter.line_segment([at(7.0, -5.5), at(7.0, 5.5)], stroke);
    }
    if optional {
        painter.circle(at(18.0, 0.0), 4.0 * scale, background, stroke);
    } else {
        painter.line_segment([at(17.0, -5.5), at(17.0, 5.5)], stroke);
    }
}

pub(super) fn legend(ui: &mut Ui) {
    let stroke = Stroke::new(1.3, ui.visuals().text_color());
    for (index, label) in ["Optional", "One", "Many"].into_iter().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let (response, painter) = ui.allocate_painter(vec2(13.0, 14.0), Sense::hover());
            let center = response.rect.center();
            match index {
                0 => {
                    painter.circle_stroke(center, 3.6, stroke);
                }
                1 => {
                    painter
                        .line_segment([center - vec2(0.0, 4.0), center + vec2(0.0, 4.0)], stroke);
                }
                _ => {
                    for y in [-4.0, 0.0, 4.0] {
                        painter.line_segment(
                            [center + vec2(-4.0, y), center + vec2(4.0, 0.0)],
                            stroke,
                        );
                    }
                }
            }
            ui.small(label);
        });
    }
}

fn paint_card(
    painter: &Painter,
    card: ScreenCard<'_>,
    table: &Table,
    style: &CardStyle<'_>,
    active: bool,
    active_column: Option<usize>,
) {
    let CardStyle { zoom, body, colors } = style;
    let zoom = *zoom;
    let outline = if active { colors.accent } else { colors.border };
    let outline = Stroke::new(if active { 1.8 } else { 1.0 }, outline);
    let rect = card.rect;
    let header = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER * zoom));
    painter.rect_filled(rect, 2, colors.table);
    painter.rect_filled(
        header,
        CornerRadius {
            nw: 2,
            ne: 2,
            sw: 0,
            se: 0,
        },
        if active {
            colors.active_header
        } else {
            colors.header
        },
    );
    if zoom >= 0.20 {
        let mut title = body.clone();
        title.size = ((body.size + 3.5) * zoom).max(8.5);
        label(
            painter,
            header.shrink2(vec2((12.0 * zoom).max(3.0), 0.0)),
            &table.name,
            title,
            Color32::WHITE,
        );
    }
    let mut font = body.clone();
    font.size = ((body.size + 1.5) * zoom).max(9.0);
    let row_height = ROW * zoom;
    let clip = painter.clip_rect();
    let start = ((clip.top() - header.bottom()) / row_height)
        .floor()
        .max(0.0) as usize;
    let end = (((clip.bottom() - header.bottom()) / row_height)
        .ceil()
        .max(0.0) as usize)
        .min(card.rows.columns.len());
    for row_index in start..end {
        let index = card.rows.columns[row_index];
        let column = &table.columns[index];
        let y = header.bottom() + row_index as f32 * row_height;
        let row = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), row_height));
        let fill = if active_column == Some(index) {
            Some(colors.selected_row)
        } else if row_index % 2 == 1 {
            Some(colors.stripe)
        } else {
            None
        };
        if let Some(fill) = fill {
            painter.rect_filled(row.intersect(rect.shrink(1.0)), 0, fill);
        }
        if zoom < 0.39 {
            continue;
        }
        let key = column.key_label();
        let key = if zoom < 0.70 {
            key.split('/').next().unwrap_or(key)
        } else {
            key
        };
        let field = |x, width| {
            Rect::from_min_size(
                row.min + vec2(x * zoom, 0.0),
                vec2(width * zoom, row_height),
            )
        };
        if !key.is_empty() {
            label(
                painter,
                field(10.0, 40.0),
                key,
                FontId::new(((body.size - 1.0) * zoom).max(8.0), font.family.clone()),
                if column.primary || column.unique {
                    colors.accent
                } else {
                    colors.foreign_key
                },
            );
        }
        label(
            painter,
            field(54.0, if zoom >= 0.70 { 171.0 } else { 241.0 }),
            &column.name,
            font.clone(),
            colors.text,
        );
        if zoom >= 0.70 {
            label(
                painter,
                field(231.0, 67.0),
                &column.data_type,
                font.clone(),
                colors.muted,
            );
        }
    }
    if card.rows.hidden > 0 && zoom >= 0.39 {
        let footer = Rect::from_min_max(
            pos2(
                rect.left() + 1.0,
                header.bottom() + card.rows.columns.len() as f32 * row_height,
            ),
            rect.max - vec2(1.0, 1.0),
        );
        if footer.intersects(clip) {
            painter.rect_filled(footer, 0, colors.stripe);
            label(
                painter,
                footer.shrink2(vec2(12.0 * zoom, 0.0)),
                &format!("{} more columns", card.rows.hidden),
                font,
                colors.accent,
            );
        }
    }
    painter.rect_stroke(rect, 2, outline, StrokeKind::Inside);
}

fn label(painter: &Painter, area: Rect, text: &str, font: FontId, color: Color32) {
    if !area.intersects(painter.clip_rect()) {
        return;
    }
    let mut job = LayoutJob::simple(text.into(), font, color, area.width());
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    painter.galley(
        pos2(area.left(), area.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, RawInput, Shape};

    use super::*;
    use crate::oracle::diagram::Column;

    #[test]
    fn optional_foreign_keys_on_the_same_column_have_separate_connected_markers() {
        let rows = VisibleRows {
            columns: &[0, 1],
            hidden: 0,
        };
        let child = ScreenCard {
            rect: Rect::from_min_size(pos2(15.0, 135.0), vec2(200.0, rows.height())),
            rows,
        };
        let parent = ScreenCard {
            rect: Rect::from_min_size(pos2(360.0, 35.0), vec2(200.0, rows.height())),
            rows,
        };
        let links = [0, 1].map(|column| Relationship {
            child: 0,
            parent: 1,
            columns: vec![(column, 0)],
            parent_optional: true,
            enabled: true,
            ..Relationship::default()
        });
        let mut routes = [
            Connector::new(0, &links[0], child, parent, -0.5, 1.0),
            Connector::new(1, &links[1], child, parent, 0.5, 1.0),
        ];
        separate_ports(&mut routes, 1.0);
        assert_eq!(
            routes[1].ports[1].point.y - routes[0].ports[1].point.y,
            12.0
        );
        let mut output = Context::default().run_ui(RawInput::default(), |ui| {
            for (route, link) in routes.iter().zip(&links) {
                route.paint(
                    ui.painter(),
                    link,
                    1.0,
                    Stroke::new(2.0, Color32::BLUE),
                    Color32::WHITE,
                );
            }
        });
        output.textures_delta.clear();
        let mut markers = 0;
        for entry in &output.shapes {
            if let Shape::Circle(circle) = &entry.shape {
                markers += 1;
                assert!(output.shapes.iter().any(|segment| {
                    matches!(segment.shape, Shape::LineSegment { points: [start, end], .. }
                        if start.y == circle.center.y && end.y == circle.center.y
                        && (start.x.min(end.x)..=start.x.max(end.x)).contains(&circle.center.x))
                }));
            }
        }
        assert_eq!(markers, 4);
    }

    #[test]
    fn paints_the_complete_card_outline_after_the_last_stripe() {
        let rows = VisibleRows {
            columns: &[0, 1],
            hidden: 0,
        };
        let card = ScreenCard {
            rect: Rect::from_min_size(pos2(20.0, 20.0), vec2(308.0, rows.height())),
            rows,
        };
        let table = Table {
            name: "SHIPPING_LABELS".into(),
            comment: None,
            columns: ["LABEL_ID", "ORDER_ID"]
                .map(|name| Column {
                    name: name.into(),
                    ..Column::default()
                })
                .into(),
        };
        let mut output = Context::default().run_ui(RawInput::default(), |ui| {
            let colors = Palette::new(ui);
            let style = CardStyle {
                zoom: 1.0,
                body: TextStyle::Body.resolve(ui.style()),
                colors: &colors,
            };
            paint_card(ui.painter(), card, &table, &style, false, None);
        });
        output.textures_delta.clear();
        let last_rectangle = output
            .shapes
            .iter()
            .rev()
            .find_map(|item| {
                if let Shape::Rect(rectangle) = &item.shape {
                    Some(rectangle)
                } else {
                    None
                }
            })
            .expect("the painted card outline");
        assert_eq!(last_rectangle.rect, card.rect);
        assert!(last_rectangle.stroke.width > 0.0);
    }
}
