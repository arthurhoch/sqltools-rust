use eframe::egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
    epaint::{CubicBezierShape, text::LayoutJob},
    pos2, vec2,
};

use crate::oracle::diagram::{Catalog, Table};

use super::layout::{HEADER, Layout, ROW};

pub(super) struct Camera {
    zoom: f32,
    offset: Vec2,
    framing: Option<Framing>,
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
    ) -> Option<Selection> {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let viewport = response.rect;
        let colors = Palette::new(ui);
        if viewport.width() < 2.0 || viewport.height() < 2.0 {
            return None;
        }
        painter.rect_filled(viewport, 0, colors.background);
        if layout.size == Vec2::ZERO {
            painter.text(
                viewport.center(),
                Align2::CENTER_CENTER,
                "Select tables to show in the diagram.",
                FontId::proportional(14.0),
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
        }
        if response.dragged() {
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
        paint_dots(&painter, viewport, origin, colors.dot);
        let screen_card = |card: Rect| {
            Rect::from_min_size(
                origin + card.min.to_vec2() * self.zoom,
                card.size() * self.zoom,
            )
        };
        let pointer = response.hover_pos();
        let hovered = pointer.filter(|_| !response.dragged()).and_then(|point| {
            layout
                .cards
                .iter()
                .position(|card| card.is_some_and(|card| screen_card(card).contains(point)))
        });
        let focused = hovered.or(current.map(|current| current.table));
        for link in layout.drawn_relationships(focused) {
            if let (Some(child), Some(parent)) =
                (layout.cards[link.child], layout.cards[link.parent])
            {
                let active = focused.is_some_and(|id| link.child == id || link.parent == id);
                let stroke = if active {
                    Stroke::new(2.0, colors.accent)
                } else {
                    Stroke::new((2.0 * self.zoom).clamp(0.55, 1.4), colors.link)
                };
                paint_link(
                    &painter,
                    screen_card(child),
                    screen_card(parent),
                    self.zoom,
                    stroke,
                );
            }
        }
        for (index, card) in layout.cards.iter().enumerate() {
            if let Some(card) = card {
                let card = screen_card(*card);
                if card.intersects(viewport) {
                    paint_card(
                        &painter,
                        card,
                        &catalog.tables[index],
                        self.zoom,
                        focused == Some(index),
                        current
                            .filter(|current| current.table == index)
                            .and_then(|current| current.column),
                        &colors,
                    );
                }
            }
        }
        if let Some(index) = hovered
            && let (Some(pointer), Some(card)) = (pointer, layout.cards[index])
        {
            let table = &catalog.tables[index];
            let offset = (pointer.y - screen_card(card).top()) / self.zoom - HEADER;
            let column = (self.zoom >= 0.64 && offset >= 0.0)
                .then_some((offset / ROW) as usize)
                .filter(|&index| index < table.columns.len());
            if response.clicked() {
                return Some(Selection {
                    table: index,
                    column,
                });
            }
            ui.ctx()
                .set_cursor_icon(eframe::egui::CursorIcon::PointingHand);
            response.on_hover_ui(|ui| {
                ui.strong(&table.name);
                if let Some(column) = column {
                    let column = &table.columns[column];
                    ui.monospace(format!("{}  {}", column.name, column.data_type));
                }
                ui.label("Click to open details");
            });
        }
        None
    }
}

struct Palette {
    background: Color32,
    dot: Color32,
    table: Color32,
    header: Color32,
    border: Color32,
    link: Color32,
    accent: Color32,
    text: Color32,
    muted: Color32,
    selected_row: Color32,
}

impl Palette {
    fn new(ui: &Ui) -> Self {
        let visuals = ui.visuals();
        let rgb = Color32::from_rgb;
        if visuals.dark_mode {
            Self {
                background: rgb(20, 27, 36),
                dot: rgb(44, 59, 74),
                table: rgb(30, 43, 57),
                header: rgb(42, 61, 80),
                border: rgb(138, 163, 186),
                link: rgb(141, 183, 217),
                accent: rgb(163, 218, 255),
                text: rgb(243, 248, 253),
                muted: rgb(193, 211, 228),
                selected_row: rgb(46, 73, 100),
            }
        } else {
            Self {
                background: rgb(243, 247, 251),
                dot: rgb(189, 204, 219),
                table: Color32::WHITE,
                header: rgb(218, 233, 247),
                border: rgb(92, 113, 137),
                link: rgb(55, 90, 124),
                accent: rgb(19, 85, 145),
                text: rgb(23, 37, 53),
                muted: rgb(55, 77, 98),
                selected_row: rgb(229, 241, 253),
            }
        }
    }
}

fn paint_dots(painter: &Painter, viewport: Rect, origin: Pos2, color: Color32) {
    const STEP: f32 = 24.0;
    let start = viewport.min
        + vec2(
            (origin.x - viewport.left()).rem_euclid(STEP),
            (origin.y - viewport.top()).rem_euclid(STEP),
        );
    let mut y = start.y;
    while y < viewport.bottom() {
        let mut x = start.x;
        while x < viewport.right() {
            painter.circle_filled(pos2(x, y), 0.8, color);
            x += STEP;
        }
        y += STEP;
    }
}

fn paint_link(painter: &Painter, child: Rect, parent: Rect, zoom: f32, stroke: Stroke) {
    let header_y = HEADER * zoom * 0.5;
    let same_column = (child.left() - parent.left()).abs() < 0.01;
    let (start, end, first, last) = if same_column {
        let start = pos2(child.right(), child.top() + header_y * 0.65);
        let end = pos2(parent.right(), parent.top() + header_y * 1.45);
        let turn = (46.0 * zoom).max(1.0);
        (start, end, start + vec2(turn, 0.0), end + vec2(turn, 0.0))
    } else {
        let (start_x, end_x) = if child.left() < parent.left() {
            (child.right(), parent.left())
        } else {
            (child.left(), parent.right())
        };
        let start = pos2(start_x, child.top() + header_y);
        let end = pos2(end_x, parent.top() + header_y);
        let middle = (start_x + end_x) * 0.5;
        (start, end, pos2(middle, start.y), pos2(middle, end.y))
    };
    let bounds = Rect::from_points(&[start, first, last, end]).expand(6.0);
    if !bounds.intersects(painter.clip_rect()) {
        return;
    }
    painter.add(CubicBezierShape::from_points_stroke(
        [start, first, last, end],
        false,
        Color32::TRANSPARENT,
        stroke,
    ));
    if zoom < 0.25 {
        return;
    }
    let wing = (5.0 * zoom).clamp(2.0, 6.0);
    let tip = end + vec2((last.x - end.x).signum() * 1.0, 0.0);
    let back = tip + vec2((last.x - end.x).signum() * wing, 0.0);
    painter.line_segment([back - vec2(0.0, wing * 0.65), tip], stroke);
    painter.line_segment([back + vec2(0.0, wing * 0.65), tip], stroke);
}

fn paint_card(
    painter: &Painter,
    card: Rect,
    table: &Table,
    zoom: f32,
    active: bool,
    active_column: Option<usize>,
    colors: &Palette,
) {
    let outline = if active { colors.accent } else { colors.border };
    let header = Rect::from_min_size(card.min, vec2(card.width(), HEADER * zoom));
    painter.rect_filled(card, 0, colors.table);
    painter.rect_filled(header, 0, colors.header);
    painter.rect_stroke(card, 0, Stroke::new(1.0, outline), StrokeKind::Inside);
    if zoom < 0.29 {
        return;
    }

    label(
        painter,
        header.shrink2(vec2(11.0 * zoom, 0.0)),
        &table.name,
        FontId::proportional((15.0 * zoom).max(8.0)),
        colors.text,
    );
    if zoom < 0.64 {
        return;
    }
    let font = FontId::monospace(11.5 * zoom);
    let row_height = ROW * zoom;
    let clip = painter.clip_rect();
    let start = ((clip.top() - header.bottom()) / row_height)
        .floor()
        .max(0.0) as usize;
    let end = (((clip.bottom() - header.bottom()) / row_height)
        .ceil()
        .max(0.0) as usize)
        .min(table.columns.len());
    for index in start..end {
        let column = &table.columns[index];
        let y = header.bottom() + index as f32 * row_height;
        let row = Rect::from_min_size(pos2(card.left(), y), vec2(card.width(), row_height));
        if active_column == Some(index) {
            painter.rect_filled(row.shrink2(vec2(1.0, 0.0)), 0, colors.selected_row);
        }
        let key = match (column.primary, column.foreign) {
            (true, true) => "PK/FK",
            (true, false) => "PK",
            (false, true) => "FK",
            (false, false) => "",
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
                field(9.0, 34.0),
                key,
                FontId::proportional(9.4 * zoom),
                colors.accent,
            );
        }
        label(
            painter,
            field(46.0, 140.0),
            &column.name,
            font.clone(),
            colors.text,
        );
        label(
            painter,
            field(192.0, 71.0),
            &column.data_type,
            font.clone(),
            colors.muted,
        );
    }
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
