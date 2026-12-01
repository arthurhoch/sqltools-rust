use std::{collections::HashSet, ops::Range};

use crate::oracle::{GridArea, GridView};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) struct Point {
    pub row: usize,
    pub column: usize,
}

impl Point {
    pub fn record(self, transposed: bool) -> usize {
        if transposed { self.column } else { self.row }
    }

    fn set_record(&mut self, transposed: bool, index: usize) {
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
    pub focus: Point,
    // An empty list means the selected records form one contiguous range.
    records: Vec<usize>,
}

impl Selection {
    pub fn select(&mut self, point: Point, extend: bool) {
        if !extend {
            self.anchor = point;
        }
        self.focus = point;
        self.records.clear();
    }

    pub fn set(&mut self, area: &GridArea) {
        if !area.rows.is_empty() {
            self.anchor.row = area.rows.start;
            self.focus.row = area.rows.end - 1;
        }
        if !area.columns.is_empty() {
            self.anchor.column = area.columns.start;
            self.focus.column = area.columns.end - 1;
        }
        self.records.clear();
    }

    pub fn area(&self, view: GridView<'_>) -> GridArea {
        let (rows, columns) = view.size();
        let range =
            |a: usize, b: usize, len: usize| a.min(b).min(len)..a.max(b).saturating_add(1).min(len);
        let mut area = GridArea {
            rows: range(self.anchor.row, self.focus.row, rows),
            columns: range(self.anchor.column, self.focus.column, columns),
        };
        if let Some(bounds) = bounds(&self.records) {
            *record_range_mut(&mut area, view.transposed) = bounds;
        }
        area
    }

    pub fn includes_record(&self, index: usize) -> bool {
        self.records.is_empty() || self.records.binary_search(&index).is_ok()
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
        let mut area = self.area(view);
        let full_records = if view.transposed {
            area.rows == whole.rows
        } else {
            area.columns == whole.columns
        };
        let mut records = if extend && full_records {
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
    }

    pub fn rebase(&mut self, before: GridView<'_>, after: GridView<'_>) {
        let mut area = self.area(before);
        let records = record_range_mut(&mut area, before.transposed);
        let mut whole = after.area();
        let visible = record_range_mut(&mut whole, after.transposed);
        if records == visible && self.records.is_empty() {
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

        let positions: Vec<_> = visible
            .clone()
            .filter(|&index| {
                after
                    .record(index)
                    .is_some_and(|row| selected.contains(&row))
            })
            .collect();
        self.set_records(after.transposed, positions);
    }

    fn set_records(&mut self, transposed: bool, records: Vec<usize>) {
        if let Some(bounds) = bounds(&records) {
            self.anchor.set_record(transposed, bounds.start);
            self.focus.set_record(transposed, bounds.end - 1);
            self.records = if bounds.len() == records.len() {
                Vec::new()
            } else {
                records
            };
        }
    }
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
