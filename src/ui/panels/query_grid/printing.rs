use crate::{
    oracle::{Cell, GridView},
    printing::{PrintCell, PrintError, PrintTable},
};

use super::{GridState, Point};

impl GridState {
    pub(in crate::ui::panels) fn print_table(
        &self,
        view: GridView<'_>,
        selection: bool,
    ) -> Result<PrintTable, PrintError> {
        if view.grid.columns.is_empty() {
            return Err(PrintError::EmptyGrid);
        }
        let order = self.order();
        let view = view.with_order(order.as_deref());
        let area = if selection {
            self.selection.area(view)
        } else {
            view.area()
        };
        let record = |index| !selection || self.selection.includes_record(index);
        let columns: Vec<_> = area
            .columns
            .filter(|&column| !view.transposed || record(column))
            .collect();
        let label = if view.transposed { "Column" } else { "Row" };
        let headers = std::iter::once(label.into())
            .chain(
                columns
                    .iter()
                    .map(|&column| view.header(column).into_owned()),
            )
            .collect();
        let masked = selection && self.selection.has_cell_changes();
        let rows = area
            .rows
            .filter(|&row| view.transposed || record(row))
            .map(|row| {
                let label = PrintCell {
                    text: view.row_label(row).into_owned(),
                    numeric: !view.transposed,
                };
                std::iter::once(label)
                    .chain(columns.iter().map(|&column| {
                        let selected =
                            !masked || self.selection.includes_cell(view, Point { row, column });
                        let cell = selected.then(|| view.cell(row, column)).flatten();
                        PrintCell {
                            text: match cell {
                                None => String::new(),
                                Some(Cell::Null) => "<null>".into(),
                                Some(cell) => cell.text().into(),
                            },
                            numeric: matches!(cell, Some(Cell::Number(_))),
                        }
                    }))
                    .collect()
            })
            .collect();
        Ok(PrintTable {
            headers,
            rows,
            repeat_first_column: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::oracle::{Column, Grid};

    use super::{super::SortColumn, *};

    fn result() -> Grid {
        Grid {
            title: "Query".into(),
            columns: ["ID", "VALUE"]
                .into_iter()
                .map(|name| Column {
                    name: name.into(),
                    data_type: "VARCHAR2".into(),
                })
                .collect(),
            rows: vec![
                vec![Cell::Number("4".into()), Cell::Text("four".into())],
                vec![Cell::Number("2".into()), Cell::Null],
                vec![Cell::Number("3".into()), Cell::Text("three".into())],
            ],
            more: None,
        }
    }

    fn cells(table: &PrintTable) -> Vec<Vec<&str>> {
        table
            .rows
            .iter()
            .map(|row| row.iter().map(|cell| cell.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn print_all_and_sparse_selection_keep_visual_cells_in_both_orientations() {
        let grid = result();
        for transposed in [false, true] {
            let initial = GridView::new(&grid, transposed);
            let mut state = GridState::default();
            state.set_sort(
                initial,
                Some(SortColumn {
                    column: 0,
                    descending: false,
                }),
            );
            let order = state.order();
            let sorted = initial.with_order(order.as_deref());
            state.selection.toggle_cell(sorted, Point::default(), false);
            let end = if transposed {
                Point { row: 1, column: 2 }
            } else {
                Point { row: 2, column: 1 }
            };
            state.selection.toggle_cell(sorted, end, true);
            let selection = state.print_table(initial, true).unwrap();
            let entire = state.print_table(initial, false).unwrap();
            assert!(selection.repeat_first_column && entire.repeat_first_column);
            if transposed {
                assert_eq!(selection.headers, ["Column", "1", "2", "3"]);
                assert_eq!(
                    cells(&selection),
                    [vec!["ID", "2", "", ""], vec!["VALUE", "", "", "four"]]
                );
                assert_eq!(
                    cells(&entire),
                    [
                        vec!["ID", "2", "3", "4"],
                        vec!["VALUE", "<null>", "three", "four"]
                    ]
                );
            } else {
                assert_eq!(selection.headers, ["Row", "ID", "VALUE"]);
                assert_eq!(
                    cells(&selection),
                    [vec!["1", "2", ""], vec!["2", "", ""], vec!["3", "", "four"]]
                );
                assert_eq!(
                    cells(&entire),
                    [
                        vec!["1", "2", "<null>"],
                        vec!["2", "3", "three"],
                        vec!["3", "4", "four"]
                    ]
                );
                assert!(selection.rows[0][1].numeric);
            }

            state.selection.toggle_record(sorted, 0, false);
            state.selection.toggle_record(sorted, 2, true);
            let records = state.print_table(initial, true).unwrap();
            if transposed {
                assert_eq!(records.headers, ["Column", "1", "3"]);
                assert_eq!(
                    cells(&records),
                    [vec!["ID", "2", "4"], vec!["VALUE", "<null>", "four"]]
                );
            } else {
                assert_eq!(
                    cells(&records),
                    [vec!["1", "2", "<null>"], vec!["3", "4", "four"]]
                );
            }
        }
    }

    #[test]
    fn empty_results_still_print_their_metadata() {
        let mut grid = result();
        grid.rows.clear();
        let state = GridState::default();
        let normal = state
            .print_table(GridView::new(&grid, false), false)
            .unwrap();
        assert_eq!(normal.headers, ["Row", "ID", "VALUE"]);
        assert!(normal.rows.is_empty());
        let pivot = state
            .print_table(GridView::new(&grid, true), false)
            .unwrap();
        assert_eq!(pivot.headers, ["Column"]);
        assert_eq!(cells(&pivot), [vec!["ID"], vec!["VALUE"]]);
    }
}
