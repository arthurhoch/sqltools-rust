use std::{cmp::Ordering, sync::Arc};

use bigdecimal::BigDecimal;

use crate::oracle::{Cell, Grid};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct SortColumn {
    pub column: usize,
    pub descending: bool,
}

pub(super) struct SortedRows {
    pub sort: SortColumn,
    pub indices: Arc<[usize]>,
    numbers: Vec<Option<Number>>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Number {
    NegativeInfinity,
    Finite(BigDecimal),
    PositiveInfinity,
    NaN,
}

impl Number {
    fn from_cell(cell: Option<&Cell>) -> Option<Self> {
        match cell? {
            Cell::Number(value) => value.parse().ok().map(Self::Finite),
            Cell::Unsupported(value) => match value.as_str() {
                "-inf" => Some(Self::NegativeInfinity),
                "inf" => Some(Self::PositiveInfinity),
                "NaN" => Some(Self::NaN),
                _ => None,
            },
            _ => None,
        }
    }
}

impl SortedRows {
    pub fn new(grid: &Grid, sort: SortColumn) -> Self {
        let mut rows = Self {
            sort,
            indices: Arc::from([]),
            numbers: Vec::new(),
        };
        rows.append(grid);
        rows
    }

    pub fn append(&mut self, grid: &Grid) {
        let old = self.indices.len();
        if old >= grid.rows.len() {
            return;
        }
        let added_rows = &grid.rows[old..];
        let numerical = !self.numbers.is_empty()
            || added_rows.iter().any(|row| {
                matches!(
                    row.get(self.sort.column),
                    Some(Cell::Number(_) | Cell::Unsupported(_))
                )
            });
        if numerical {
            self.numbers.resize_with(old, || None);
            self.numbers.extend(
                added_rows
                    .iter()
                    .map(|row| Number::from_cell(row.get(self.sort.column))),
            );
        }
        let compare = |left, right| self.compare(grid, left, right);
        let mut added: Vec<_> = (old..grid.rows.len()).collect();
        added.sort_unstable_by(|&left, &right| compare(left, right));
        if old == 0 {
            self.indices = added.into();
            return;
        }

        // Copy the unchanged prefix in bulk. Sequential fetches often sort after it.
        let prefix = self
            .indices
            .partition_point(|&existing| compare(existing, added[0]).is_le());
        let mut merged = Vec::with_capacity(grid.rows.len());
        merged.extend_from_slice(&self.indices[..prefix]);
        let mut previous = self.indices[prefix..].iter().copied().peekable();
        for row in added {
            while previous
                .peek()
                .is_some_and(|&existing| compare(existing, row).is_le())
            {
                merged.extend(previous.next());
            }
            merged.push(row);
        }
        merged.extend(previous);
        self.indices = merged.into();
    }

    fn compare(&self, grid: &Grid, left: usize, right: usize) -> Ordering {
        let value = |row: usize| {
            grid.rows[row]
                .get(self.sort.column)
                .filter(|cell| !matches!(cell, Cell::Null))
        };
        // Match Oracle's default NULLS LAST for ascending and NULLS FIRST for descending.
        let order = match (value(left), value(right)) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => match (
                self.numbers.get(left).and_then(Option::as_ref),
                self.numbers.get(right).and_then(Option::as_ref),
            ) {
                (Some(a), Some(b)) => a.cmp(b),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => a.text().cmp(b.text()),
            },
        };
        let order = if self.sort.descending {
            order.reverse()
        } else {
            order
        };
        order.then_with(|| left.cmp(&right))
    }
}
