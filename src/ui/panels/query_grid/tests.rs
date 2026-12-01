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

fn key_events(key: Key, modifiers: Modifiers) -> Vec<egui::Event> {
    vec![
        egui::Event::ModifiersChanged(modifiers),
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        },
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}

#[test]
fn sorting_and_fetch_preserve_exact_values_ties_and_selected_records() {
    let row =
        |number: &str, label: &str| vec![Cell::Number(number.into()), Cell::Text(label.into())];
    let mut grid = result(0);
    grid.rows = vec![
        row("10", "ten"),
        row("2", "first tie"),
        row("2.00", "second tie"),
        vec![Cell::Null, Cell::Text("null".into())],
    ];
    let mut state = GridState::default();
    let ascending = SortColumn {
        column: 0,
        descending: false,
    };
    state.set_sort(GridView::new(&grid, false), Some(ascending));
    state.selection.set(&GridArea {
        rows: 1..3,
        columns: 0..2,
    });
    state.selection_explicit = true;
    let copy = |state: &GridState, grid: &Grid, all| {
        state.request(
            GridView::new(grid, false),
            Transfer::Copy,
            GridFormat::Tsv,
            false,
            all,
            false,
        )
    };
    let pending = copy(&state, &grid, false);

    grid.rows.extend([
        row("4", "four"),
        row("2", "third tie"),
        row("10000000000000000000000000000000000002", "larger"),
        row("10000000000000000000000000000000000001", "smaller"),
    ]);
    state.rows_appended(&grid, false);
    let selected = "2.00\tsecond tie\n10\tten";
    assert_eq!(copy(&state, &grid, false).render(&grid).unwrap(), selected);
    assert_eq!(pending.render(&grid).unwrap(), selected);
    let sorted = copy(&state, &grid, true).render(&grid).unwrap();
    let labels: Vec<_> = sorted
        .lines()
        .map(|line| line.split_once('\t').unwrap().1)
        .collect();
    assert_eq!(
        labels,
        [
            "first tie",
            "second tie",
            "third tie",
            "four",
            "ten",
            "smaller",
            "larger",
            "null"
        ]
    );
    assert_eq!(grid.rows[0][0].text(), "10");

    state.set_sort(
        GridView::new(&grid, false),
        Some(SortColumn {
            descending: true,
            ..ascending
        }),
    );
    let sorted = copy(&state, &grid, true).render(&grid).unwrap();
    let labels: Vec<_> = sorted
        .lines()
        .map(|line| line.split_once('\t').unwrap().1)
        .collect();
    assert_eq!(
        labels,
        [
            "null",
            "larger",
            "smaller",
            "ten",
            "four",
            "first tie",
            "second tie",
            "third tie"
        ]
    );
    state.set_sort(GridView::new(&grid, false), None);
    assert!(
        copy(&state, &grid, true)
            .render(&grid)
            .unwrap()
            .starts_with("10\tten\n")
    );
}

#[test]
fn disjoint_records_copy_in_visual_order_in_both_orientations() {
    let grid = result(5);
    for transposed in [false, true] {
        let mut state = GridState::default();
        let view = GridView::new(&grid, transposed);
        state.set_sort(
            view,
            Some(SortColumn {
                column: 0,
                descending: true,
            }),
        );
        let order = state.order();
        let sorted = view.with_order(order.as_deref());
        state.selection.toggle_record(sorted, 0, false);
        state.selection.toggle_record(sorted, 4, true);
        state.selection.toggle_record(sorted, 2, true);
        state.selection.toggle_record(sorted, 2, true);
        let selection = state.request(view, Transfer::Copy, GridFormat::Tsv, false, false, false);
        let text = selection.render(&grid).unwrap();
        assert_eq!(
            text,
            if transposed {
                "4\t0\nrow\trow"
            } else {
                "4\trow\n0\trow"
            }
        );
    }
}

#[test]
fn header_context_menu_orders_the_grid() {
    let context = ui_test_context();
    let grid = result(4);
    let view = GridView::new(&grid, false);
    let mut state = GridState::default();
    let mut frame = |events| {
        let mut header = None;
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..frame_input()
            },
            |ui| {
                show(
                    ui,
                    "sort-grid",
                    view,
                    &mut state,
                    OutputOptions {
                        format: GridFormat::Tsv,
                        headers: false,
                    },
                );
                header = context
                    .read_response(ui.make_persistent_id("sort-grid").with(("column", 0_usize)));
            },
        );
        let button = output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Sort Descending" => {
                Some(text.galley.rect.translate(text.pos.to_vec2()).center())
            }
            _ => None,
        });
        output.textures_delta.clear();
        (header.unwrap().rect.center(), button, state.order())
    };
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    let (header, _, _) = frame(Vec::new());
    frame(click(header, egui::PointerButton::Secondary, true));
    frame(click(header, egui::PointerButton::Secondary, false));
    let button = frame(Vec::new()).1.expect("header sort action is visible");
    frame(click(button, egui::PointerButton::Primary, true));
    let (_, _, sorted) = frame(click(button, egui::PointerButton::Primary, false));
    assert_eq!(sorted.as_deref(), Some([3, 2, 1, 0].as_slice()));
}

#[test]
fn find_shortcuts_move_and_wrap_in_sorted_visual_order() {
    let context = ui_test_context();
    let mut grid = result(4);
    grid.rows[3][1] = Cell::Text("São Bernardo".into());
    grid.rows[1][1] = Cell::Text("São Paulo".into());
    let view = GridView::new(&grid, false);
    let mut state = GridState::default();
    state.set_sort(
        view,
        Some(SortColumn {
            column: 0,
            descending: true,
        }),
    );
    let mut frame = |events, focus_grid| {
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..frame_input()
            },
            |ui| {
                if focus_grid {
                    ui.memory_mut(|memory| {
                        memory.request_focus(ui.make_persistent_id("find-grid"))
                    });
                }
                state.find_shortcuts(&context);
                show(
                    ui,
                    "find-grid",
                    view,
                    &mut state,
                    OutputOptions {
                        format: GridFormat::Tsv,
                        headers: false,
                    },
                );
            },
        );
        output.textures_delta.clear();
        (state.selection.focus.row, state.selection.focus.column)
    };
    frame(Vec::new(), true);
    frame(key_events(Key::F, Modifiers::COMMAND), false);
    frame(vec![egui::Event::Text("sÃO".into())], false);
    assert_eq!(
        frame(key_events(Key::Enter, Modifiers::NONE), false),
        (0, 1)
    );
    assert_eq!(frame(key_events(Key::F3, Modifiers::NONE), false), (2, 1));
    assert_eq!(frame(key_events(Key::F3, Modifiers::NONE), false), (0, 1));
    assert_eq!(frame(key_events(Key::F3, Modifiers::SHIFT), false), (2, 1));
}

#[test]
fn copies_selected_and_all_headers_without_query_rows() {
    let grid = result(0);
    for transposed in [false, true] {
        let context = ui_test_context();
        let view = GridView::new(&grid, transposed);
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
    let view = GridView::new(&grid, false);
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
    assert_eq!(output.render(&grid).unwrap(), "0\n1");
}

#[test]
fn transposed_paint_cost_is_bounded_by_the_viewport() {
    let context = ui_test_context();
    let grid = result(25_000);
    let mut state = GridState::default();
    state.set_sort(
        GridView::new(&grid, true),
        Some(SortColumn {
            column: 0,
            descending: true,
        }),
    );
    let mut output = context.run_ui(frame_input(), |ui| {
        show(
            ui,
            "wide-grid",
            GridView::new(&grid, true),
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
