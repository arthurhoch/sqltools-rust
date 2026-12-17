use super::*;
use crate::oracle::{Column, Grid};

#[test]
fn viewer_actions_use_the_full_grid_for_one_cell_and_preserve_a_rotated_selection() {
    let grid = result(12);
    let mut state = GridState::default();
    let view = GridView::new(&grid, false);
    state.selection.select(Point { row: 5, column: 0 }, false);
    let quick = state.request(
        view,
        Transfer::Preview,
        GridFormat::Html,
        true,
        false,
        false,
    );
    assert_eq!(quick.area, view.area());
    state.selection.select(Point { row: 7, column: 1 }, true);
    state.rotate();
    for operation in [Transfer::Preview, Transfer::ExportAndOpen] {
        let request = state.request(
            GridView::new(&grid, true),
            operation,
            GridFormat::Csv,
            true,
            false,
            false,
        );
        assert_eq!(
            request.render(&grid).unwrap(),
            "ID,5,6,7\nNAME,row,row,row\n"
        );
    }
}

#[test]
fn page_navigation_uses_fully_visible_records_on_both_axes() {
    let viewport = Rect::from_min_size(pos2(5.0, 3.0), vec2(280.0, ROW_HEIGHT + ROW_HEIGHT * 5.0));
    let page = Page::rows(viewport, ROW_HEIGHT, ROW_HEIGHT);
    assert_eq!(page.target(RecordMove::PageDown, 2, 1000), 4);
    assert_eq!(page.target(RecordMove::PageDown, 4, 1000), 8);
    assert_eq!(page.target(RecordMove::PageUp, 3, 1000), 1);
    assert_eq!(page.target(RecordMove::PageUp, 1, 1000), 0);
    let mut columns = Columns {
        widths: vec![60.0, 120.0, 40.0, 150.0],
        ..Default::default()
    };
    columns.update_edges();
    let rotated = Page::columns(viewport, 45.0, &columns);
    assert_eq!(rotated.target(RecordMove::PageDown, 0, 4), 2);
    assert_eq!(rotated.target(RecordMove::PageDown, 2, 4), 3);
    assert_eq!(rotated.target(RecordMove::PageUp, 2, 4), 1);
    assert_eq!(rotated.target(RecordMove::End, 0, 0), 0);
}

#[test]
fn rotate_round_trip_preserves_disjoint_selection_and_focused_field() {
    let grid = result(1000);
    let mut state = GridState::default();
    let view = GridView::new(&grid, false);
    state.selection.select(
        Point {
            row: 400,
            column: 1,
        },
        false,
    );
    state
        .selection
        .toggle_cell(view, Point { row: 98, column: 0 }, true);
    state.selection_explicit = true;
    let focus = state.selection.focus;
    let copy = state.selected_headers(view);
    state.rotate();
    let rotated = GridView::new(&grid, true);
    assert!(state.selection.includes_cell(
        rotated,
        Point {
            row: 1,
            column: 400
        }
    ));
    assert!(
        state
            .selection
            .includes_cell(rotated, Point { row: 0, column: 98 })
    );
    assert!(!state.selection.includes_cell(
        rotated,
        Point {
            row: 0,
            column: 400
        }
    ));
    assert_eq!(state.current_record(true), focus.row);
    state.rotate();
    assert_eq!(state.selected_headers(view), copy);
    assert!(state.selection.focus == focus && state.selection_explicit);
    state.move_record(RecordMove::End, false, grid.rows.len());
    assert_eq!(state.selection.focus.row, 999);
    assert_eq!(state.selection.focus.column, focus.column);
    state.rotate();
    state.move_record(RecordMove::Home, true, grid.rows.len());
    assert_eq!(state.selection.focus.column, 0);
    assert_eq!(state.selection.focus.row, focus.column);
}

#[test]
fn sizing_to_data_includes_preview_and_sizing_to_headers_can_shrink_it() {
    let mut grid = result(10);
    grid.rows[9][1] = Cell::Text("A long visible value that needs room".into());
    let mut state = GridState::default();
    let view = GridView::new(&grid, false);
    let mut output = ui_test_context().run_ui(frame_input(), |ui| {
        state.fit_columns(ui, view, true);
        let data = state.columns.widths[1];
        assert!(data >= font_width(ui, Default::default(), grid.rows[9][1].text()));
        state.fit_columns(ui, view, false);
        assert!(state.columns.widths[1] < data);
        assert!(state.columns.widths[1] >= font_width(ui, Default::default(), "NAME"));
        assert_eq!(
            state.columns.edges[2],
            state.columns.widths.iter().sum::<f32>()
        );
    });
    output.textures_delta.clear();
}

#[test]
fn header_divider_double_click_measures_values_beyond_the_first_paint_sample() {
    let ctx = ui_test_context();
    let mut grid = result(1000);
    grid.rows[999][1] = Cell::Text("A late value that needs a substantially wider column".into());
    let mut state = GridState::default();
    let mut frame = |events| {
        let mut handle = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..frame_input()
            },
            |ui| {
                show(
                    ui,
                    "resize-grid",
                    GridView::new(&grid, false),
                    &mut state,
                    OutputOptions {
                        format: GridFormat::Tsv,
                        headers: false,
                    },
                );
                let id = ui
                    .make_persistent_id("resize-grid")
                    .with(("resize", 1usize));
                handle = ctx.read_response(id).map(|r| r.rect.center());
            },
        );
        output.textures_delta.clear();
        (handle.unwrap(), state.columns.widths.clone())
    };
    let (pos, initial) = frame(Vec::new());
    for pressed in [true, false, true, false] {
        frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    let (_, resized) = frame(Vec::new());
    assert_eq!(initial[0], resized[0]);
    assert!(resized[1] > initial[1] + 100.0);
}

#[test]
fn grid_home_end_and_paging_keep_the_other_axis_like_the_classic_grid() {
    let ctx = ui_test_context();
    let grid = result(1000);
    let mut state = GridState::default();
    let mut frame = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..frame_input()
            },
            |ui| {
                ui.memory_mut(|memory| memory.request_focus(ui.make_persistent_id("page-grid")));
                show(
                    ui,
                    "page-grid",
                    GridView::new(&grid, false),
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
    frame(Vec::new());
    assert_eq!(frame(key_events(Key::End, Modifiers::NONE)), (0, 1));
    let (page_end, field) = frame(key_events(Key::PageDown, Modifiers::NONE));
    assert!(page_end > 0 && page_end < 20 && field == 1);
    assert_eq!(frame(key_events(Key::PageUp, Modifiers::NONE)), (0, 1));
    assert_eq!(frame(key_events(Key::End, Modifiers::CTRL)), (999, 1));
    assert_eq!(frame(key_events(Key::Home, Modifiers::CTRL)), (0, 1));
    assert_eq!(frame(key_events(Key::Home, Modifiers::NONE)), (0, 0));
}

#[test]
fn classic_grid_lines_respect_the_theme_and_custom_colors() {
    let mut style = Appearance::default();
    assert_eq!(grid_lines(style, false), Some(crate::ui::theme::CONTROL));
    assert_eq!(grid_lines(style, true), None);
    style.background = Some([30, 35, 44]);
    assert_eq!(grid_lines(style, false), None);
    style.lines = Some([76, 81, 83]);
    for dark in [false, true] {
        assert_eq!(grid_lines(style, dark), Some(Color32::from_rgb(76, 81, 83)));
    }
}

#[test]
fn classic_grid_selection_remains_legible_on_null_and_search_hits() {
    let context = ui_test_context();
    crate::ui::theme::apply_style(&context, false);
    let mut frame = context.run_ui(egui::RawInput::default(), |ui| {
        for (row, cell) in [Cell::Null, Cell::Text("item".into())].iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(110.0, ROW_HEIGHT), Sense::hover());
            paint_cell(
                ui,
                rect,
                cell,
                row,
                (true, false, true),
                &Default::default(),
                "VARCHAR2",
            );
        }
    });
    frame.textures_delta.clear();
    let mut fills = 0;
    let mut white_labels = 0;
    for shape in &frame.shapes {
        match &shape.shape {
            egui::Shape::Rect(rect) if rect.fill == Color32::from_rgb(0, 120, 215) => fills += 1,
            egui::Shape::Text(label) if label.fallback_color == Color32::WHITE => white_labels += 1,
            _ => {}
        }
    }
    assert_eq!(fills, 2);
    assert_eq!(white_labels, 2);
}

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
fn sparse_cells_keep_their_fields_through_sorted_fetch_and_pending_output() {
    for transposed in [false, true] {
        let mut grid = result(0);
        let record = |id: &str, name: &str| vec![Cell::Number(id.into()), Cell::Text(name.into())];
        grid.rows = vec![record("4", "four"), record("2", "two")];
        let mut state = GridState::default();
        let sort = SortColumn {
            column: 0,
            descending: false,
        };
        let initial = GridView::new(&grid, transposed);
        state.set_sort(initial, Some(sort));
        let order = state.order();
        let sorted = initial.with_order(order.as_deref());
        state
            .selection
            .toggle_cell(sorted, Point { row: 0, column: 0 }, false);
        state
            .selection
            .toggle_cell(sorted, Point { row: 1, column: 1 }, true);
        state.selection_explicit = true;
        let output = |state: &GridState, grid: &Grid, format| {
            state.request(
                GridView::new(grid, transposed),
                Transfer::Copy,
                format,
                false,
                false,
                false,
            )
        };
        let pending = output(&state, &grid, GridFormat::Tsv);

        grid.rows.push(record("3", "three"));
        state.rows_appended(&grid, transposed);
        assert_eq!(pending.render(&grid).unwrap(), "2\t\n\tfour");
        assert_eq!(
            output(&state, &grid, GridFormat::Tsv)
                .render(&grid)
                .unwrap(),
            if transposed {
                "2\t\t\n\t\tfour"
            } else {
                "2\t\n\t\n\tfour"
            }
        );
        assert_eq!(
            output(&state, &grid, GridFormat::Csv)
                .render(&grid)
                .unwrap(),
            if transposed {
                "2,,\n,,four\n"
            } else {
                "2,\n,\n,four\n"
            }
        );
        let options = OutputOptions {
            format: GridFormat::Tsv,
            headers: false,
        };
        let view = GridView::new(&grid, transposed);
        let focused_row = state.request_scope(view, Transfer::Copy, options, Scope::Rows, false);
        let focused_column =
            state.request_scope(view, Transfer::Copy, options, Scope::Columns, false);
        assert_eq!(
            focused_row.render(&grid).unwrap(),
            if transposed {
                "two\tthree\tfour"
            } else {
                "4\tfour"
            }
        );
        assert_eq!(
            focused_column.render(&grid).unwrap(),
            if transposed {
                "4\nfour"
            } else {
                "two\nthree\nfour"
            }
        );
        let plain = output(&state, &grid, GridFormat::PlainText)
            .render(&grid)
            .unwrap();
        assert_eq!(plain.split_whitespace().collect::<Vec<_>>(), ["2", "four"]);
        let html = output(&state, &grid, GridFormat::Html)
            .render(&grid)
            .unwrap();
        assert!(html.contains(">2</td>") && html.contains(">four</td>"));
        for unselected in [">3</td>", ">4</td>", ">two</td>", ">three</td>"] {
            assert!(!html.contains(unselected));
        }
        if !transposed {
            let xml = output(&state, &grid, GridFormat::XmlAttributes)
                .render(&grid)
                .unwrap();
            let xml = roxmltree::Document::parse(&xml).unwrap();
            let rows: Vec<_> = xml
                .root_element()
                .children()
                .filter(roxmltree::Node::is_element)
                .collect();
            assert_eq!(rows[0].attribute("ID"), Some("2"));
            assert_eq!(rows[0].attribute("NAME"), None);
            assert_eq!(rows[1].attributes().len(), 0);
            assert_eq!(rows[2].attribute("ID"), None);
            assert_eq!(rows[2].attribute("NAME"), Some("four"));
            let xml = output(&state, &grid, GridFormat::XmlElements)
                .render(&grid)
                .unwrap();
            let xml = roxmltree::Document::parse(&xml).unwrap();
            let fields: Vec<_> = xml
                .root_element()
                .descendants()
                .filter(|element| element.has_tag_name("ID") || element.has_tag_name("NAME"))
                .map(|element| (element.tag_name().name(), element.text()))
                .collect();
            assert_eq!(fields, [("ID", Some("2")), ("NAME", Some("four"))]);
        }
        for format in [
            GridFormat::SqlValues,
            GridFormat::SqlExpression,
            GridFormat::SqlInList,
            GridFormat::SqlInserts,
        ] {
            let error = output(&state, &grid, format).render(&grid).unwrap_err();
            assert!(error.to_string().contains("rectangular selection"));
        }

        let order = state.order();
        let sorted = GridView::new(&grid, transposed).with_order(order.as_deref());
        state.selection.toggle_cell(sorted, Point::default(), true);
        assert_eq!(
            output(&state, &grid, GridFormat::Tsv)
                .render(&grid)
                .unwrap(),
            "four"
        );
        assert_eq!(
            output(&state, &grid, GridFormat::SqlValues)
                .render(&grid)
                .unwrap(),
            "'four'\n"
        );
    }
}

#[test]
fn control_click_adds_an_individual_cell_to_the_real_grid_selection() {
    let context = ui_test_context();
    let grid = result(3);
    let view = GridView::new(&grid, false);
    let mut state = GridState::default();
    let mut frame = |events| {
        let mut observed = None;
        let mut coordinates = None;
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..frame_input()
            },
            |ui| {
                observed = show(
                    ui,
                    "cell-grid",
                    view,
                    &mut state,
                    OutputOptions {
                        format: GridFormat::Tsv,
                        headers: false,
                    },
                );
                let id = ui.make_persistent_id("cell-grid");
                let first = context
                    .read_response(id.with((0_usize, 0_usize)))
                    .unwrap()
                    .rect
                    .center();
                let last = context
                    .read_response(id.with((2_usize, 1_usize)))
                    .unwrap()
                    .rect
                    .center();
                coordinates = Some((first, last));
            },
        );
        output.textures_delta.clear();
        (observed, coordinates.unwrap())
    };
    let (_, (first, last)) = frame(Vec::new());
    let click = |pos, modifiers, pressed| {
        vec![
            egui::Event::ModifiersChanged(modifiers),
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            },
        ]
    };
    for pressed in [true, false] {
        frame(click(first, Modifiers::NONE, pressed));
    }
    for pressed in [true, false] {
        frame(click(last, Modifiers::CTRL, pressed));
    }
    let (copied, _) = frame(vec![
        egui::Event::ModifiersChanged(Modifiers::NONE),
        egui::Event::Copy,
    ]);
    let Some(GridEvent::Output(copy)) = copied else {
        panic!("grid should handle Copy");
    };
    assert_eq!(copy.render(&grid).unwrap(), "0\t\n\t\n\trow");
}

#[test]
fn drag_preview_is_bounded_at_utf8_and_line_boundaries() {
    let wide = "🌎".repeat(DRAG_PREVIEW_BYTES);
    let preview = drag_preview(&wide);
    assert!(preview.ends_with('…'));
    assert_eq!(preview.trim_end_matches('…').len(), DRAG_PREVIEW_BYTES);
    assert_eq!(
        drag_preview("one\ntwo\nthree\nfour\nfive\nsix\nseven"),
        "one\ntwo\nthree\nfour\nfive\nsix…"
    );
    assert_eq!(drag_preview("a\nb\n"), "a\nb\n");
}

#[test]
fn drag_tooltip_shows_a_preview_without_consuming_the_worksheet_drop() {
    let context = ui_test_context();
    let pos = pos2(240.0, 105.0);
    let payload = "α→β".repeat(DRAG_PREVIEW_BYTES);
    let preview = drag_preview(&payload);
    let frame = |pressed: Option<bool>| {
        let mut events = vec![egui::Event::PointerMoved(pos)];
        if let Some(pressed) = pressed {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        let mut drop = None;
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..frame_input()
            },
            |ui| {
                let id = ui.make_persistent_id("drag-preview-test");
                show_drag_preview(ui, id);
                let target = ui.interact(
                    Rect::from_center_size(pos, vec2(40.0, 40.0)),
                    id.with("worksheet"),
                    Sense::hover(),
                );
                drop = target
                    .dnd_release_payload::<GridDrop>()
                    .map(|payload| payload.0.clone());
            },
        );
        let shown = output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == preview.as_ref())
        });
        output.textures_delta.clear();
        (shown, drop)
    };

    frame(None);
    DragAndDrop::set_payload(&context, GridDrop(payload.clone()));
    frame(Some(true));
    assert_eq!(frame(None), (true, None));
    assert_eq!(frame(Some(false)), (false, Some(payload.clone())));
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
fn control_double_click_inserts_only_field_names_in_both_orientations() {
    for transposed in [false, true] {
        let context = ui_test_context();
        let grid = result(3);
        let mut state = GridState::default();
        let mut frame = |events| {
            let mut event = None;
            let mut field = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    events,
                    ..frame_input()
                },
                |ui| {
                    event = show(
                        ui,
                        "fields",
                        GridView::new(&grid, transposed),
                        &mut state,
                        OutputOptions {
                            format: GridFormat::PlainText,
                            headers: false,
                        },
                    );
                    let id = ui.make_persistent_id("fields");
                    let axis = if transposed { "row" } else { "column" };
                    field = context.read_response(id.with((axis, 1_usize)));
                },
            );
            output.textures_delta.clear();
            (field.unwrap().rect.center(), event)
        };
        let pos = frame(Vec::new()).0;
        for click in 1..=2 {
            for pressed in [true, false] {
                let (_, event) = frame(vec![
                    egui::Event::ModifiersChanged(Modifiers::CTRL),
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::CTRL,
                    },
                ]);
                if click == 2 && !pressed {
                    assert!(matches!(event, Some(GridEvent::InsertColumn(name)) if name == "NAME"));
                } else {
                    assert!(event.is_none());
                }
            }
        }
    }
}

#[test]
fn value_panel_uses_the_sorted_cell_in_both_orientations() {
    let context = ui_test_context();
    let mut grid = result(4);
    grid.rows[3][1] = Cell::Text("first line\nlast line".into());
    let mut state = GridState::default();
    assert!(!state.show_value);
    state.show_value = true;
    state.set_sort(
        GridView::new(&grid, false),
        Some(SortColumn {
            column: 0,
            descending: true,
        }),
    );
    for transposed in [false, true] {
        state.reset_orientation();
        let focus = if transposed {
            Point { row: 1, column: 0 }
        } else {
            Point { row: 0, column: 1 }
        };
        state.selection.select(focus, false);
        let mut output = context.run_ui(frame_input(), |ui| {
            let event = show(
                ui,
                "value-test",
                GridView::new(&grid, transposed),
                &mut state,
                OutputOptions {
                    format: GridFormat::PlainText,
                    headers: false,
                },
            );
            assert!(event.is_none());
        });
        output.textures_delta.clear();
        for label in ["NAME · VARCHAR2", "first line\nlast line", "Copy value"] {
            assert!(
                output.shapes.iter().any(|s| matches!(&s.shape,
                egui::Shape::Text(t) if t.galley.text() == label)),
                "Missing {label}"
            );
        }
    }
}

#[test]
fn value_panel_only_loads_a_deferred_lob_on_explicit_request() {
    let context = ui_test_context();
    let mut grid = result(1);
    let lob = crate::oracle::LobPreview::fixture(42);
    grid.rows[0][0] = Cell::DeferredLob(lob.clone());
    let mut state = GridState {
        show_value: true,
        ..Default::default()
    };
    let mut frame = |events| {
        let mut event = None;
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..frame_input()
            },
            |ui| {
                event = show(
                    ui,
                    "lob-test",
                    GridView::new(&grid, false),
                    &mut state,
                    OutputOptions {
                        format: GridFormat::PlainText,
                        headers: false,
                    },
                );
            },
        );
        output.textures_delta.clear();
        let mut load = None;
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                assert_ne!(text.galley.text(), "Copy value");
                if text.galley.text() == "Load preview…" {
                    load = Some(text.pos + text.galley.size() / 2.0);
                }
            }
        }
        (event, load)
    };
    let (event, load) = frame(Vec::new());
    assert!(event.is_none());
    let pos = load.unwrap();
    for pressed in [true, false] {
        let (event, _) = frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
        if pressed {
            assert!(event.is_none());
        } else {
            assert!(matches!(event, Some(GridEvent::DeferredCell(_, 42))));
        }
    }
    lob.cache_preview("partial…".into());
    assert!(matches!(frame(Vec::new()), (None, None)));
}

#[test]
fn pivot_labels_fit_rendered_names_and_shrink_with_the_viewport() {
    let context = ui_test_context();
    let mut grid = result(0);
    let mut columns = Columns::default();
    let mut output = context.run_ui(frame_input(), |ui| {
        let short = columns.row_label_width(ui, GridView::new(&grid, true));
        assert!(short < 134.0);
        grid.columns[0].name = "LONG_COLUMN_NAME_".repeat(5);
        columns = Columns::default();
        let view = GridView::new(&grid, true);
        assert_eq!(
            columns.row_label_width(ui, view),
            ui.available_width() / 3.0
        );
        ui.set_max_width(270.0);
        assert_eq!(columns.row_label_width(ui, view), 90.0);
    });
    output.textures_delta.clear();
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

#[test]
fn held_drag_scrolls_from_inside_the_edge_and_stops_on_release() {
    exercise_held_drag(&result(1000));
}

#[test]
#[ignore = "requires the disposable 1,000-table metadata export in SQLTOOLS_TEST_UI_CATALOG"]
fn held_drag_over_oracle_catalog() {
    #[derive(serde::Deserialize)]
    struct Table {
        name: String,
        columns: Vec<serde::de::IgnoredAny>,
    }
    let path = std::env::var_os("SQLTOOLS_TEST_UI_CATALOG").unwrap();
    let tables: Vec<Table> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(tables.len(), 1000);
    let mut grid = result(0);
    grid.columns[0].name = "COLUNAS".into();
    grid.columns[1].name = "TABLE_NAME".into();
    grid.rows = tables
        .into_iter()
        .map(|table| {
            vec![
                Cell::Number(table.columns.len().to_string()),
                Cell::Text(table.name),
            ]
        })
        .collect();
    exercise_held_drag(&grid);
}

fn exercise_held_drag(data: &Grid) {
    for (pivot, header) in [(false, false), (false, true), (true, true), (true, false)] {
        let ctx = ui_test_context();
        let view = GridView::new(data, pivot);
        let mut state = GridState::default();
        let mut start = Pos2::ZERO;
        let mut frame = |events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..frame_input()
                },
                |ui| {
                    show(
                        ui,
                        "edge",
                        view,
                        &mut state,
                        OutputOptions {
                            format: GridFormat::Tsv,
                            headers: false,
                        },
                    );
                    let id = ui.make_persistent_id("edge");
                    let key = if !header {
                        id.with((0_usize, 0_usize))
                    } else if pivot {
                        id.with(("column", 0_usize))
                    } else {
                        id.with(("row", 0_usize))
                    };
                    if let Some(hit) = ctx.read_response(key) {
                        start = hit.rect.center();
                    }
                },
            );
            output.textures_delta.clear();
            (
                start,
                state.selection.area(view),
                state.current_record(pivot),
                state.drag_offset,
            )
        };
        let (start, ..) = frame(vec![]);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
        let edge = if pivot {
            pos2(637.0, start.y)
        } else {
            pos2(start.x, 317.0)
        };
        frame(vec![egui::Event::PointerMoved(edge)]);
        let first = frame(vec![]).2;
        for _ in 0..60 {
            frame(vec![]);
        }
        let (_, area, last, _) = frame(vec![]);
        assert!(
            last > first,
            "pivot={pivot}, header={header}, first={first}, last={last}"
        );
        if pivot {
            assert_eq!(area.columns, 0..last + 1);
            assert_eq!(area.rows.len(), if header { 2 } else { 1 });
        } else {
            assert_eq!(area.rows, 0..last + 1);
            assert_eq!(area.columns.len(), if header { 2 } else { 1 });
        }
        let near = if pivot {
            pos2(47.0, start.y)
        } else {
            pos2(start.x, 22.0)
        };
        frame(vec![egui::Event::PointerMoved(near)]);
        for _ in 0..15 {
            frame(vec![]);
        }
        let (_, _, up, offset) = frame(vec![button(near, false)]);
        assert!(up < last);
        assert!(offset.is_none());
        for _ in 0..5 {
            assert_eq!(frame(vec![]).2, up);
        }
    }
}

#[test]
fn quick_drag_between_paints_keeps_the_final_record() {
    let ctx = ui_test_context();
    let data = result(1000);
    let view = GridView::new(&data, false);
    for header in [true, false] {
        let mut state = GridState::default();
        let mut frame = |events| {
            let mut points = [Pos2::ZERO; 2];
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..frame_input()
                },
                |ui| {
                    show(
                        ui,
                        "quick",
                        view,
                        &mut state,
                        OutputOptions {
                            format: GridFormat::Csv,
                            headers: true,
                        },
                    );
                    let id = ui.make_persistent_id("quick");
                    points = [1_usize, 7_usize].map(|r| {
                        let key = if header {
                            id.with(("row", r))
                        } else {
                            id.with((r, 0_usize))
                        };
                        ctx.read_response(key).unwrap().rect.center()
                    });
                },
            );
            out.textures_delta.clear();
            points
        };
        let [start, end] = frame(vec![]);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![
            egui::Event::PointerMoved(start),
            button(start, true),
            egui::Event::PointerMoved(end),
            button(end, false),
        ]);
        let area = state.selection.area(view);
        assert_eq!(area.rows, 1..8);
        assert_eq!(area.columns.len(), if header { 2 } else { 1 });
        assert!(state.selecting.is_none() && state.drag_offset.is_none());
    }
}

#[test]
fn fast_drag_past_an_edge_reveals_the_whole_record_without_cross_axis_scroll() {
    let data = result(1000);
    for pivot in [false, true] {
        let view = GridView::new(&data, pivot);
        let ctx = ui_test_context();
        let mut state = GridState::default();
        // Overflow both axes so a whole record must not reveal its last field.
        state.settings.lines = if pivot { 6 } else { 2 };
        let mut frame = |events| {
            let mut selected = None;
            let mut origin = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        vec2(if pivot { 359.0 } else { 237.0 }, 179.0),
                    )),
                    ..frame_input()
                },
                |ui| {
                    show(
                        ui,
                        "fast-edge",
                        view,
                        &mut state,
                        OutputOptions {
                            format: GridFormat::Csv,
                            headers: false,
                        },
                    );
                    let id = ui.make_persistent_id("fast-edge");
                    let header = if pivot { "column" } else { "row" };
                    selected = ctx.read_response(id.with((header, state.current_record(pivot))));
                    origin = ctx
                        .read_response(id.with((if pivot { "row" } else { "column" }, 0_usize)))
                        .map(|h| h.rect.min);
                },
            );
            out.textures_delta.clear();
            (selected, origin, state.current_record(pivot))
        };
        let (header, origin, _) = frame(vec![]);
        let start = header.unwrap().rect.center();
        let end = if pivot {
            pos2(390.0, start.y)
        } else {
            pos2(start.x, 196.0)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let (_, _, last) = frame(vec![
            egui::Event::PointerMoved(start),
            button(start, true),
            egui::Event::PointerMoved(end),
            button(end, false),
        ]);
        assert!(last > 0);
        for _ in 0..4 {
            frame(vec![]);
        }
        let (header, after, current) = frame(vec![]);
        let hit = header.expect("endpoint remains on screen");
        assert_eq!(current, last);
        assert_eq!(hit.rect, hit.interact_rect, "pivot={pivot}");
        assert_eq!(origin.unwrap(), after.unwrap());
        assert_eq!(hit.rect, frame(vec![]).0.unwrap().rect);
    }
}

#[test]
fn shift_header_keeps_the_anchor_when_extending_backwards_and_forwards() {
    let data = result(1000);
    for pivot in [false, true] {
        let view = GridView::new(&data, pivot);
        let mut selection = Selection::default();
        let header = |n| {
            if pivot {
                GridArea {
                    rows: 0..2,
                    columns: n..n + 1,
                }
            } else {
                GridArea {
                    rows: n..n + 1,
                    columns: 0..2,
                }
            }
        };
        selection.set(&header(4));
        for (record, expected) in [(1, 1..5), (8, 4..9), (4, 4..5)] {
            selection.extend_header(&header(record), !pivot);
            let area = selection.area(view);
            assert_eq!(selection.focus.record(pivot), record);
            if pivot {
                assert_eq!(area.columns, expected);
                assert_eq!(area.rows, 0..2);
            } else {
                assert_eq!(area.rows, expected);
                assert_eq!(area.columns, 0..2);
            }
        }
    }
}

#[test]
fn configured_font_and_widths_survive_query_refresh_and_wrap_at_row_end() {
    let ctx = ui_test_context();
    let grid = result(100);
    let mut state = GridState::default();
    let mut prefs = GridSettings {
        wrap: true,
        lines: 2,
        ..Default::default()
    };
    prefs.appearance[0].size = 16;
    state.configure(&prefs);
    state.widths.insert("NAME".into(), 231.0);
    state.reset_view();
    state.selection.select(Point { row: 0, column: 1 }, false);
    state.reveal_focus = true;
    for events in [vec![], key_events(Key::ArrowRight, Modifiers::NONE)] {
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                ..frame_input()
            },
            |ui| {
                show(
                    ui,
                    "styled",
                    GridView::new(&grid, false),
                    &mut state,
                    OutputOptions {
                        headers: true,
                        format: GridFormat::Tsv,
                    },
                );
                let id = ui.make_persistent_id("styled");
                let rect = ctx.read_response(id.with((0_usize, 1_usize))).unwrap().rect;
                assert_eq!(rect.width(), 231.0);
                assert!(rect.height() > 50.0);
            },
        );
        out.textures_delta.clear();
    }
    assert_eq!(
        (state.selection.focus.row, state.selection.focus.column),
        (1, 0)
    );
}
