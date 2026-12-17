use super::super::grid_transfer::{GridTransferEvent, GridTransferJob};
use super::*;
use crate::oracle::Event;
use crate::oracle::{Cell, Column, Grid};
use egui::{Context, Pos2, Rect, Shape, epaint::ClippedShape};
use std::time::Duration;

fn grid(count: usize) -> Grid {
    Grid {
        title: "Sample".into(),
        columns: vec![Column {
            name: "DESCRIPTION".into(),
            data_type: "VARCHAR2".into(),
        }],
        rows: (1..=count)
            .map(|n| {
                vec![Cell::Text(format!(
                    "Table number {n} with an extended description"
                ))]
            })
            .collect(),
        more: None,
    }
}

#[test]
fn viewer_icons_open_distinct_completed_exports_without_a_save_dialog() {
    let ctx = Context::default();
    let mut app = App::initialize(&ctx, None, Vec::new());
    let mut data = grid(1000);
    data.rows[999][0] = Cell::Text("São Paulo <b> &".into());
    app.document_mut().results.add_grid(data, None, None);
    let mut paths = Vec::new();
    for index in [19, 20] {
        let pos = icon(&frame(&mut app, &ctx, 660.0, Vec::new()), index, 660.0);
        for pressed in [true, false] {
            frame(
                &mut app,
                &ctx,
                660.0,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(!app.document().results.output_dialog_open());
        let path = if index == 19 {
            let Some(GridTransferJob::Working(rx)) = app.grid_transfer.take() else {
                panic!("expected HTML job")
            };
            let GridTransferEvent::ReadyToOpen(path) =
                rx.recv_timeout(Duration::from_secs(20)).unwrap().unwrap()
            else {
                panic!("HTML was not ready")
            };
            let html = std::fs::read_to_string(&path).unwrap();
            assert!(html.contains("São Paulo &lt;b&gt; &amp;") && html.ends_with("</html>\n"));
            path
        } else {
            let worker = app.worker.as_ref().unwrap();
            let path = loop {
                match worker
                    .events
                    .recv_timeout(Duration::from_secs(20))
                    .unwrap()
                    .1
                {
                    Event::ExportReadyToOpen(path) => break path,
                    Event::Error { .. } | Event::Finished => panic!("CSV did not complete"),
                    _ => {}
                }
            };
            assert_eq!(
                csv::Reader::from_path(&path).unwrap().records().count(),
                1000
            );
            path
        };
        assert!(path.starts_with(app.viewer_directory.as_ref().unwrap().path()));
        paths.push(path);
    }
    assert_ne!(paths[0], paths[1]);
    assert!(paths.iter().all(|p| p.is_file()));
    drop(app);
    assert!(paths.iter().all(|p| !p.exists()));
}

#[test]
fn grid_menu_exposes_all_classic_commands_in_order_with_and_without_results() {
    let ctx = Context::default();
    let mut app = App::initialize(&ctx, None, Vec::new());
    for available in [false, true] {
        if available {
            app.document_mut().results.add_grid(grid(4), None, None);
        }
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.grid_menu(ui));
        out.textures_delta.clear();
        let labels = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut iter = labels.iter();
        for command in [
            "Size Columns to Data",
            "Size Columns to Headers",
            "Copy",
            "Copy Column Header",
            "Copy All Column Headers",
            "Copy Row",
            "Copy All",
            "Open in Editor",
            "Export…",
            "Export and Shell Open…",
            "Format Options",
        ] {
            assert!(
                iter.any(|label| *label == command),
                "missing {command} in {labels:?}"
            );
        }
    }
}

#[test]
fn elapsed_times_are_in_seconds_for_complete_and_partial_pages() {
    let mut results = Results::default();
    let mut first = grid(10);
    first.more = Some(7);
    results.start_query(first, String::new(), true, Some(Duration::from_millis(430)));
    let timing = |r: &Results| r.grids[0].timing().unwrap();
    assert_eq!(timing(&results), "First batch 0.430 s · Loading page…");
    results.finish_query_page(7, grid(10), Some(Duration::from_millis(1234)));
    assert_eq!(timing(&results), "First batch 0.430 s · Page 1.234 s");
    results.begin_run();
    results.start_query(
        grid(10),
        String::new(),
        false,
        Some(Duration::from_millis(430)),
    );
    assert_eq!(timing(&results), "0.430 s");
}

#[test]
fn pin_prevents_automatic_tab_switches_and_clear_only_removes_the_active_result() {
    let mut results = Results {
        pinned: true,
        tab: ResultTab::Statistics,
        ..Default::default()
    };
    results.begin_run();
    results.add_grid(grid(1), None, None);
    results.add_grid(grid(2), None, None);
    assert!(results.tab == ResultTab::Statistics);
    results.pinned = false;
    results.auto_tab(ResultTab::Query);
    results.clear_current();
    assert_eq!(results.active, 0);
    assert_eq!(results.grids[0].grid.rows.len(), 1);
    assert!(!results.can_run(Command::Move(RecordMove::End)));
    results.clear_current();
    assert!(results.grids.is_empty());
    assert!(
        TOOLS
            .iter()
            .all(|(_, _, command)| !results.can_run(*command))
    );
}

fn frame(app: &mut App, ctx: &Context, width: f32, events: Vec<egui::Event>) -> Vec<ClippedShape> {
    let mut frame = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 260.0))),
            time: Some(ctx.input(|i| i.time) + 0.25),
            events,
            ..Default::default()
        },
        |ui| app.result_panel(ui),
    );
    frame.textures_delta.clear();
    frame.shapes
}

fn icon(shapes: &[ClippedShape], index: usize, width: f32) -> Pos2 {
    shapes
        .iter()
        .find_map(|shape| {
            let Shape::Rect(rect) = &shape.shape else {
                return None;
            };
            let uv = rect.brush.as_ref()?.uv;
            if (uv.left() * 22.0).round() as usize != index {
                return None;
            }
            assert!(
                rect.rect.right() <= width && shape.clip_rect.expand(1.0).contains_rect(rect.rect),
                "result command {index} at {width} was clipped"
            );
            Some(rect.rect.center())
        })
        .unwrap_or_else(|| panic!("result command {index} at {width} is missing"))
}

#[test]
fn result_toolbar_clicks_move_and_rotate_a_thousand_records_at_different_widths() {
    for (width, dark) in [(320.0, false), (660.0, false), (1120.0, true)] {
        let ctx = Context::default();
        let mut app = App::initialize(&ctx, None, Vec::new());
        crate::ui::theme::apply_style(&ctx, dark);
        app.document_mut().results.add_grid(grid(1000), None, None);
        let shapes = frame(&mut app, &ctx, width, Vec::new());
        let positions = TOOLS.map(|(index, _, _)| icon(&shapes, index, width));
        let mut click = |index: usize| {
            let pos = positions[index - 6];
            for pressed in [true, false] {
                frame(
                    &mut app,
                    &ctx,
                    width,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            let shapes = frame(&mut app, &ctx, width, Vec::new());
            let result = &app.document().results;
            let current = result.query_grid.current_record(result.pivot);
            let label = format!("Record {} of 1000", current + 1);
            assert!(
                shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == label)),
                "Missing {label} after command {index} at width {width}. Labels {:?}",
                shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) => Some(t.galley.text()),
                        _ => None,
                    })
                    .take(24)
                    .collect::<Vec<_>>()
            );
            (result.pivot, current)
        };
        assert_eq!(click(12), (false, 1));
        assert!(click(13).1 > 1);
        assert_eq!(click(10), (false, 0));
        assert_eq!(click(14), (false, 999));
        assert_eq!(click(6), (true, 999));
        assert_eq!(click(11), (true, 998));
        assert_eq!(click(9), (true, 0));
        assert_eq!(click(6), (false, 0));
        assert_eq!(click(7), (false, 0));
        assert_eq!(click(8), (false, 0));
    }
}
