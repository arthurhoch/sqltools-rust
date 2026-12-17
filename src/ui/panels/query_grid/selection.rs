use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use crate::oracle::{GridArea, GridView};

#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub(super) struct Point {
    pub row: usize,
    pub column: usize,
}

impl Point {
    pub fn record(self, transposed: bool) -> usize {
        if transposed { self.column } else { self.row }
    }

    pub(super) fn set_record(&mut self, transposed: bool, index: usize) {
        if transposed {
            self.column = index;
        } else {
            self.row = index;
        }
    }
}

#[derive(Default)]
pub(super) struct Selection {
    anchor: Point,
    end: Point,
    pub focus: Point,
    // An empty list means the selected records form one contiguous range.
    records: Vec<usize>,
    // Toggle individual cells relative to the selected rectangle or records.
    cell_changes: HashSet<Point>,
    cell_bounds: Option<CellBounds>,
}

struct CellBounds {
    area: GridArea,
    count: usize,
}

pub(super) struct CellMask {
    base: GridArea,
    records: Vec<usize>,
    changes: HashSet<Point>,
    transposed: bool,
}

impl CellMask {
    pub fn contains(&self, row: usize, column: usize) -> bool {
        let point = Point { row, column };
        base_contains(&self.base, &self.records, self.transposed, point)
            ^ self.changes.contains(&point)
    }
}

impl Selection {
    pub(super) fn transpose(&mut self) {
        let swap = |p: Point| Point {
            row: p.column,
            column: p.row,
        };
        self.anchor = swap(self.anchor);
        self.end = swap(self.end);
        self.focus = swap(self.focus);
        self.cell_changes = self.cell_changes.drain().map(swap).collect();
        if let Some(bounds) = &mut self.cell_bounds {
            std::mem::swap(&mut bounds.area.rows, &mut bounds.area.columns);
        }
    }

    pub fn select(&mut self, point: Point, extend: bool) {
        if !extend {
            self.anchor = point;
        }
        self.end = point;
        self.reset_granularity();
    }

    pub fn set(&mut self, area: &GridArea) {
        if !area.rows.is_empty() {
            self.anchor.row = area.rows.start;
            self.end.row = area.rows.end - 1;
        }
        if !area.columns.is_empty() {
            self.anchor.column = area.columns.start;
            self.end.column = area.columns.end - 1;
        }
        self.reset_granularity();
    }

    pub(super) fn extend_header(&mut self, area: &GridArea, row_header: bool) {
        let anchor = self.anchor;
        self.set(area);
        if row_header {
            self.anchor.row = anchor.row;
        } else {
            self.anchor.column = anchor.column;
        }
    }

    fn reset_granularity(&mut self) {
        self.focus = self.end;
        self.records.clear();
        self.cell_changes.clear();
        self.cell_bounds = None;
    }

    pub fn area(&self, view: GridView<'_>) -> GridArea {
        self.cell_bounds
            .as_ref()
            .map_or_else(|| self.base_area(view), |bounds| bounds.area.clone())
    }

    fn base_area(&self, view: GridView<'_>) -> GridArea {
        let (rows, columns) = view.size();
        let range =
            |a: usize, b: usize, len: usize| a.min(b).min(len)..a.max(b).saturating_add(1).min(len);
        let mut area = GridArea {
            rows: range(self.anchor.row, self.end.row, rows),
            columns: range(self.anchor.column, self.end.column, columns),
        };
        if let Some(bounds) = bounds(&self.records) {
            *record_range_mut(&mut area, view.transposed) = bounds;
        }
        area
    }

    pub fn includes_record(&self, index: usize) -> bool {
        self.has_cell_changes() || in_records(&self.records, index)
    }

    pub fn includes_cell(&self, view: GridView<'_>, point: Point) -> bool {
        base_contains(&self.base_area(view), &self.records, view.transposed, point)
            ^ self.cell_changes.contains(&point)
    }

    pub fn has_cell_changes(&self) -> bool {
        self.cell_bounds.is_some()
    }

    pub fn cell_mask(&self, view: GridView<'_>) -> Option<CellMask> {
        let bounds = self.cell_bounds.as_ref()?;
        if bounds.count
            == bounds
                .area
                .rows
                .len()
                .saturating_mul(bounds.area.columns.len())
        {
            return None;
        }
        Some(CellMask {
            base: self.base_area(view),
            records: self.records.clone(),
            changes: self.cell_changes.clone(),
            transposed: view.transposed,
        })
    }

    pub fn toggle_cell(&mut self, view: GridView<'_>, point: Point, extend: bool) {
        if !extend {
            self.select(point, false);
            return;
        }
        let (area, rows, columns) = self.base_shape(view);
        let count = self
            .cell_bounds
            .as_ref()
            .map_or(rows.saturating_mul(columns), |bounds| bounds.count);
        let included = base_contains(&area, &self.records, view.transposed, point)
            ^ self.cell_changes.contains(&point);
        if count == 1 && included {
            return;
        }
        if !self.cell_changes.remove(&point) {
            self.cell_changes.insert(point);
        }
        self.focus = point;
        self.measure_cells(view);
    }

    pub fn compact_records(&self, view: GridView<'_>, area: &mut GridArea) -> Option<Vec<usize>> {
        if self.records.is_empty() {
            return None;
        }
        let range = record_range_mut(area, view.transposed);
        let records: Vec<_> = self
            .records
            .iter()
            .filter(|index| range.contains(index))
            .filter_map(|&index| view.record(index))
            .collect();
        *range = 0..records.len();
        Some(records)
    }

    pub fn toggle_record(&mut self, view: GridView<'_>, index: usize, extend: bool) {
        let whole = view.area();
        let mut area = self.base_area(view);
        let full_records = if view.transposed {
            area.rows == whole.rows
        } else {
            area.columns == whole.columns
        };
        let mut records = if extend && full_records && !self.has_cell_changes() {
            let range = record_range_mut(&mut area, view.transposed);
            if self.records.is_empty() {
                range.clone().collect()
            } else {
                std::mem::take(&mut self.records)
            }
        } else {
            Vec::new()
        };
        match records.binary_search(&index) {
            Ok(position) if records.len() > 1 => {
                records.remove(position);
            }
            Ok(_) => {}
            Err(position) => records.insert(position, index),
        }
        self.set(&whole);
        self.set_records(view.transposed, records);
        self.focus = self.end;
    }

    pub fn rebase(&mut self, before: GridView<'_>, after: GridView<'_>) {
        let mut area = self.base_area(before);
        let records = record_range_mut(&mut area, before.transposed);
        let mut whole = after.area();
        let visible = record_range_mut(&mut whole, after.transposed);
        if records == visible && self.records.is_empty() && self.cell_changes.is_empty() {
            return;
        }
        let selected: HashSet<_> = if self.records.is_empty() {
            records
                .clone()
                .filter_map(|index| before.record(index))
                .collect()
        } else {
            self.records
                .iter()
                .filter_map(|&index| before.record(index))
                .collect()
        };
        if selected.is_empty() {
            return;
        }

        let active = before.record(self.focus.record(before.transposed));
        let mut cells = HashMap::<_, Vec<_>>::new();
        for point in self.cell_changes.drain() {
            if let Some(record) = before.record(point.record(before.transposed)) {
                cells.entry(record).or_default().push(point);
            }
        }
        let mut positions = Vec::new();
        for index in visible.clone() {
            let Some(record) = after.record(index) else {
                continue;
            };
            if selected.contains(&record) {
                positions.push(index);
            }
            if active == Some(record) {
                self.focus.set_record(after.transposed, index);
            }
            self.cell_changes
                .extend(
                    cells
                        .remove(&record)
                        .into_iter()
                        .flatten()
                        .map(|mut point| {
                            point.set_record(after.transposed, index);
                            point
                        }),
                );
        }
        self.set_records(after.transposed, positions);
        self.measure_cells(after);
    }

    fn set_records(&mut self, transposed: bool, records: Vec<usize>) {
        if let Some(bounds) = bounds(&records) {
            self.anchor.set_record(transposed, bounds.start);
            self.end.set_record(transposed, bounds.end - 1);
            self.records = if bounds.len() == records.len() {
                Vec::new()
            } else {
                records
            };
        }
    }

    fn base_shape(&self, view: GridView<'_>) -> (GridArea, usize, usize) {
        let area = self.base_area(view);
        let (mut rows, mut columns) = (area.rows.len(), area.columns.len());
        if !self.records.is_empty() {
            if view.transposed {
                columns = self.records.len();
            } else {
                rows = self.records.len();
            }
        }
        (area, rows, columns)
    }

    fn measure_cells(&mut self, view: GridView<'_>) {
        if self.cell_changes.is_empty() {
            self.cell_bounds = None;
            return;
        }
        let (base, base_rows, base_columns) = self.base_shape(view);
        let mut count = base_rows.saturating_mul(base_columns);
        let mut removed_rows = HashMap::new();
        let mut removed_columns = HashMap::new();
        let (mut added_rows, mut added_columns) = (0..0, 0..0);
        for &point in &self.cell_changes {
            if base_contains(&base, &self.records, view.transposed, point) {
                *removed_rows.entry(point.row).or_insert(0) += 1;
                *removed_columns.entry(point.column).or_insert(0) += 1;
                count -= 1;
            } else {
                added_rows = enclosing(added_rows, point.row..point.row + 1);
                added_columns = enclosing(added_columns, point.column..point.column + 1);
                count += 1;
            }
        }
        let (row_indices, column_indices) = if view.transposed {
            (&[][..], self.records.as_slice())
        } else {
            (self.records.as_slice(), &[][..])
        };
        let rows = trim(base.rows, row_indices, &removed_rows, base_columns);
        let columns = trim(base.columns, column_indices, &removed_columns, base_rows);
        self.cell_bounds = Some(CellBounds {
            area: GridArea {
                rows: enclosing(rows, added_rows),
                columns: enclosing(columns, added_columns),
            },
            count,
        });
    }
}

fn base_contains(area: &GridArea, records: &[usize], transposed: bool, point: Point) -> bool {
    area.rows.contains(&point.row)
        && area.columns.contains(&point.column)
        && in_records(records, point.record(transposed))
}

fn in_records(records: &[usize], index: usize) -> bool {
    records.is_empty() || records.binary_search(&index).is_ok()
}

fn enclosing(a: Range<usize>, b: Range<usize>) -> Range<usize> {
    if a.is_empty() {
        b
    } else if b.is_empty() {
        a
    } else {
        a.start.min(b.start)..a.end.max(b.end)
    }
}

fn trim(
    mut range: Range<usize>,
    indices: &[usize],
    removed: &HashMap<usize, usize>,
    all: usize,
) -> Range<usize> {
    if all == 0 {
        return 0..0;
    }
    let remains = |index| in_records(indices, index) && removed.get(&index) != Some(&all);
    while !range.is_empty() && !remains(range.start) {
        range.start += 1;
    }
    while !range.is_empty() && !remains(range.end - 1) {
        range.end -= 1;
    }
    range
}

fn record_range_mut(area: &mut GridArea, transposed: bool) -> &mut Range<usize> {
    if transposed {
        &mut area.columns
    } else {
        &mut area.rows
    }
}

fn bounds(records: &[usize]) -> Option<Range<usize>> {
    Some(*records.first()?..records.last()? + 1)
}
