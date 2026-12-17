use super::{GridState, GridView, Point, Rect, Ui, Vec2, egui, vec2};

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Cells,
    Records(usize),
}

// Start inside the edge, including when the window ends at the desktop boundary.
// Use elapsed time, not a fixed number of pixels per repaint.
fn velocity(pos: f32, min: f32, max: f32) -> f32 {
    let band = 14.0_f32.min((max - min) * 0.22);
    let distance = (pos - min).min(max - pos);
    if distance >= band {
        return 0.0;
    }
    let direction = if pos < (min + max) * 0.5 { -1.0 } else { 1.0 };
    direction * (55.0 + 13.0 * (band - distance)).min(960.0)
}

// Release can land between paints, while the edge cell is only a sliver.
// Move just enough to show it, without panning across a cell larger than the viewport.
fn reveal(start: f32, end: f32, offset: f32, extent: f32) -> f32 {
    let far = end - extent;
    offset.clamp(start.min(far), start.max(far)) - offset
}

impl GridState {
    // A short drag can deliver both button events before the next paint,
    // with no intermediate frame in which egui reports drag_started().
    pub(super) fn capture_press(&mut self, ui: &Ui, grid: Rect) {
        let press = ui.input(|input| {
            input.events.iter().rev().find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => Some(*pos),
                _ => None,
            })
        });
        if let Some(pos) = press {
            self.drag_press = (grid.contains(pos)
                && ui.ctx().layer_id_at(pos) == Some(ui.layer_id()))
            .then_some(pos);
        }
    }

    pub(super) fn finish_drag(
        &mut self,
        ui: &Ui,
        view: GridView<'_>,
        clip: Rect,
        offset: Vec2,
        row_height: f32,
    ) -> bool {
        let (rows, columns) = view.size();
        if rows == 0 || columns == 0 || !clip.is_positive() {
            return false;
        }
        let Some(start) = self.drag_press else {
            return false;
        };
        let Some(end) = ui.input(|i| i.pointer.interact_pos()) else {
            return false;
        };
        let delta = end - start;
        if self.selecting.is_none() {
            if delta.length() < 6.0
                || ui.input(|i| i.modifiers.alt || i.modifiers.command)
                || egui::DragAndDrop::has_payload_of_type::<super::GridDrop>(ui.ctx())
            {
                return false;
            }
            let local = start - clip.min + offset;
            let point = Point {
                row: (local.y / row_height) as usize,
                column: self
                    .columns
                    .edges
                    .partition_point(|&x| x <= local.x)
                    .saturating_sub(1),
            };
            if point.row >= rows || point.column >= columns {
                return false;
            }
            if start.x < clip.left()
                && start.y >= clip.top()
                && !view.transposed
                && delta.y.abs() >= delta.x.abs()
            {
                self.selecting = Some(Drag::Records(point.row));
            } else if start.y < clip.top()
                && start.x >= clip.left()
                && view.transposed
                && delta.x.abs() >= delta.y.abs()
            {
                let edges = &self.columns.edges;
                if (local.x - edges[point.column]).min(edges[point.column + 1] - local.x) < 3.0 {
                    return false;
                }
                self.selecting = Some(Drag::Records(point.column));
            } else if clip.contains(start) {
                self.selection
                    .select(point, ui.input(|i| i.modifiers.shift));
                self.selecting = Some(Drag::Cells);
            } else {
                return false;
            }
            self.selection_explicit = true;
        }
        self.extend_drag(ui, view, clip, offset, row_height);
        true
    }

    pub(super) fn start_record_drag(&mut self, ui: &Ui, view: GridView<'_>, record: usize) -> bool {
        let delta = ui.input(
            |i| match (i.pointer.press_origin(), i.pointer.interact_pos()) {
                (Some(origin), Some(current)) => current - origin,
                _ => i.pointer.delta(),
            },
        );
        let along_records = if view.transposed {
            delta.x.abs() >= delta.y.abs()
        } else {
            delta.y.abs() >= delta.x.abs()
        };
        if !along_records || ui.input(|i| i.modifiers.alt) {
            return false;
        }
        self.selection_explicit = true;
        self.selecting = Some(Drag::Records(record));
        ui.ctx().request_repaint();
        true
    }

    pub(super) fn extend_drag(
        &mut self,
        ui: &Ui,
        view: GridView<'_>,
        clip: Rect,
        offset: Vec2,
        row_height: f32,
    ) {
        let Some(drag) = self.selecting else { return };
        let (rows, columns) = view.size();
        let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        if !clip.is_positive() || rows == 0 || columns == 0 {
            return;
        }
        // Just outside an exactly aligned edge, include the next record too.
        let local =
            (offset + (pos - clip.min).clamp(Vec2::splat(-0.25), clip.size())).max(Vec2::ZERO);
        let point = Point {
            row: ((local.y / row_height) as usize).min(rows - 1),
            column: self
                .columns
                .edges
                .partition_point(|&x| x <= local.x)
                .saturating_sub(1)
                .min(columns - 1),
        };
        let released = ui.input(|i| i.pointer.primary_released());
        let mut movement = if released {
            let edges = &self.columns.edges;
            vec2(
                reveal(
                    edges[point.column],
                    edges[point.column + 1],
                    offset.x,
                    clip.width(),
                ),
                reveal(
                    point.row as f32 * row_height,
                    (point.row + 1) as f32 * row_height,
                    offset.y,
                    clip.height(),
                ),
            )
        } else {
            let dt = ui.input(|i| i.stable_dt.clamp(0.001, 0.05));
            vec2(
                velocity(pos.x, clip.left(), clip.right()),
                velocity(pos.y, clip.top(), clip.bottom()),
            ) * dt
        };
        match drag {
            Drag::Cells => self.selection.select(point, true),
            Drag::Records(anchor) => {
                let mut start = Point::default();
                let mut end = Point {
                    row: rows - 1,
                    column: columns - 1,
                };
                start.set_record(view.transposed, anchor);
                end.set_record(view.transposed, point.record(view.transposed));
                self.selection.select(start, false);
                self.selection.select(end, true);
                if view.transposed {
                    movement.y = 0.0;
                } else {
                    movement.x = 0.0;
                }
            }
        }
        let bounds = vec2(self.columns.edges[columns], rows as f32 * row_height);
        let next = (offset + movement).clamp(Vec2::ZERO, (bounds - clip.size()).max(Vec2::ZERO));
        if (next - offset).length_sq() > 0.001 {
            if released {
                ui.scroll_with_delta_animation(offset - next, egui::style::ScrollAnimation::none());
            } else {
                self.drag_offset = Some(next);
            }
            ui.ctx().request_repaint();
        }
    }
}
