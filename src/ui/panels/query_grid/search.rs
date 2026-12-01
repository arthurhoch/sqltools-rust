use eframe::egui::{self, Id, Key, Modifiers, TextEdit, Ui};
use regex::{Regex, RegexBuilder};

use crate::oracle::{Cell, GridView};

use super::selection::Point;

const SCAN_CELLS: usize = 8_192;
const SCAN_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Next,
    Previous,
}

#[derive(Default)]
pub(super) struct Search {
    pub open: bool,
    focus: bool,
    query: String,
    case_sensitive: bool,
    pattern: Option<Regex>,
    pending: Option<Direction>,
    scan: Option<Scan>,
    found: Option<bool>,
}

struct Scan {
    direction: Direction,
    next: usize,
    remaining: usize,
}

impl Search {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub fn step(&mut self, direction: Direction) {
        if self.open && self.pattern.is_some() {
            self.pending = Some(direction);
        } else {
            self.open();
        }
    }

    pub fn field_id(grid: Id) -> Id {
        grid.with("find-text")
    }

    pub fn close(&mut self) {
        self.open = false;
        self.pending = None;
        self.scan = None;
    }

    pub fn data_changed(&mut self) {
        let direction = self.scan.take().map(|scan| scan.direction);
        self.pending = self.pending.or(direction);
        if self.found == Some(false) {
            self.found = None;
        }
    }

    pub fn show(&mut self, ui: &mut Ui, grid: Id) {
        if !self.open {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let text = ui.add(
                TextEdit::singleline(&mut self.query)
                    .id(Self::field_id(grid))
                    .hint_text("Find in grid…")
                    .desired_width(180.0),
            );
            if std::mem::take(&mut self.focus) {
                text.request_focus();
            }
            let case_changed = ui
                .checkbox(&mut self.case_sensitive, "Match Case")
                .changed();
            if text.changed() || case_changed {
                self.pattern = (!self.query.is_empty())
                    .then(|| {
                        RegexBuilder::new(&regex::escape(&self.query))
                            .case_insensitive(!self.case_sensitive)
                            .build()
                            .ok()
                    })
                    .flatten();
                self.found = None;
                self.scan = None;
            }
            let enter = (text.has_focus() || text.lost_focus())
                && ui.input(|input| {
                    input.key_pressed(Key::Enter)
                        && !(input.modifiers.ctrl || input.modifiers.command || input.modifiers.alt)
                });
            let backwards = ui.input(|input| input.modifiers.contains(Modifiers::SHIFT));
            for (label, direction) in [("Previous", Direction::Previous), ("Next", Direction::Next)]
            {
                if ui
                    .add_enabled(self.pattern.is_some(), egui::Button::new(label))
                    .clicked()
                    || enter && backwards == matches!(direction, Direction::Previous)
                {
                    self.pending = Some(direction);
                    text.request_focus();
                }
            }
            if ui
                .small_button("×")
                .on_hover_text("Close Grid Find")
                .clicked()
            {
                self.close();
                ui.memory_mut(|memory| memory.request_focus(grid));
            }
            if self.scan.is_some() {
                ui.label("Searching…");
            } else if self.found == Some(false) {
                ui.label("No match in the loaded rows");
            }
        });
    }

    pub fn navigate(&mut self, ui: &Ui, view: GridView<'_>, focus: Point) -> Option<Point> {
        if self.pending.is_none() && self.scan.is_none() {
            return None;
        }
        let (rows, columns) = view.size();
        let length = rows.checked_mul(columns)?;
        if let Some(direction) = self.pending.take() {
            if length == 0 || self.pattern.is_none() {
                self.found = Some(false);
                ui.ctx().request_repaint();
                return None;
            }
            let mut next = focus.row.min(rows - 1) * columns + focus.column.min(columns - 1);
            if self.found.is_some() {
                next = step(next, length, direction);
            }
            self.scan = Some(Scan {
                direction,
                next,
                remaining: length,
            });
        }
        let mut scan = self.scan.take()?;
        let mut bytes = 0;
        for _ in 0..scan.remaining.min(SCAN_CELLS) {
            let point = Point {
                row: scan.next / columns,
                column: scan.next % columns,
            };
            if let Some(cell) = view.cell(point.row, point.column) {
                if self.matches(cell) {
                    self.found = Some(true);
                    ui.ctx().request_repaint();
                    return Some(point);
                }
                bytes += cell.text().len();
            }
            scan.next = step(scan.next, length, scan.direction);
            scan.remaining -= 1;
            if bytes >= SCAN_BYTES {
                break;
            }
        }
        if scan.remaining == 0 {
            self.found = Some(false);
        } else {
            self.scan = Some(scan);
        }
        ui.ctx().request_repaint();
        None
    }

    pub fn matches(&self, cell: &Cell) -> bool {
        self.open
            && self
                .pattern
                .as_ref()
                .is_some_and(|pattern| pattern.is_match(cell.text()))
    }
}

fn step(index: usize, length: usize, direction: Direction) -> usize {
    match direction {
        Direction::Next if index == length - 1 => 0,
        Direction::Next => index + 1,
        Direction::Previous if index == 0 => length - 1,
        Direction::Previous => index - 1,
    }
}

#[cfg(test)]
mod tests {
    use crate::oracle::{Column, Grid};

    use super::*;

    #[test]
    fn a_long_search_yields_to_the_ui_before_reaching_later_rows() {
        let context = egui::Context::default();
        let text = Cell::Text("x".repeat(SCAN_BYTES / 8));
        let mut grid = Grid {
            title: String::new(),
            columns: vec![Column {
                name: "VALUE".into(),
                data_type: "CLOB".into(),
            }],
            rows: vec![vec![text]; 8],
            more: Some(1),
        };
        grid.rows.push(vec![Cell::Text("target".into())]);
        let mut search = Search {
            open: true,
            pattern: Some(Regex::new("target").unwrap()),
            pending: Some(Direction::Next),
            ..Default::default()
        };
        let frame = |search: &mut Search| {
            let mut found = None;
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                found = search.navigate(ui, GridView::new(&grid, false), Point::default());
            });
            output.textures_delta.clear();
            found.map(|point| point.row)
        };
        assert_eq!(frame(&mut search), None);
        assert!(search.scan.is_some());
        assert_eq!(frame(&mut search), Some(8));
        assert!(search.scan.is_none());
    }
}
