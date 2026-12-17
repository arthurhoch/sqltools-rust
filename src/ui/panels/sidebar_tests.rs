use super::*;
use egui::{Context, Pos2, Rect, Shape, epaint::ClippedShape, pos2};

fn table(name: &str) -> ObjectRef {
    ObjectRef {
        owner: "LAB".into(),
        kind: "TABLE".into(),
        name: name.into(),
        status: "VALID".into(),
    }
}

fn render(context: &Context, app: &mut App, at: Pos2, scroll: f32) -> Vec<ClippedShape> {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080.0, 620.0))),
        time: Some(context.input(|input| input.time) + 0.25),
        events: vec![egui::Event::PointerMoved(at)],
        ..Default::default()
    };
    let mut frame = context.run_ui(input, |ui| {
        ui.input_mut(|input| input.smooth_scroll_delta.y = scroll);
        app.desktop(ui);
    });
    frame.textures_delta.clear();
    frame.shapes
}

fn labels(shapes: &[ClippedShape], panel: Rect) -> Vec<&str> {
    shapes
        .iter()
        .filter_map(|shape| {
            if let Shape::Text(text) = &shape.shape
                && panel.contains(text.pos)
                && text.visual_bounding_rect().intersects(shape.clip_rect)
            {
                return Some(text.galley.text());
            }
            None
        })
        .collect()
}

fn exercise_list(objects: Vec<ObjectRef>, dark: bool, scale: f32) {
    assert_eq!(objects.len(), 1000);
    let context = Context::default();
    let mut app = App::initialize(&context, None, Vec::new());
    app.preferences.settings.classic_layout = true;
    crate::ui::theme::apply_style(&context, dark);
    context.set_pixels_per_point(scale);
    app.session.connection = Some("Offline UI test".into());
    app.present_side_tab(SideTab::Objects);
    app.browser.schema = "LAB".into();
    app.browser.replace_objects(objects);
    let mouse = pos2(72.0, 360.0);
    render(&context, &mut app, mouse, 0.0);
    let first = render(&context, &mut app, mouse, 0.0);
    let left = app.browser_rect.unwrap();
    let top = labels(&first, left);
    assert!(top.contains(&app.browser.objects[0].name.as_str()));
    assert!(top.contains(&"Refresh"));
    for shape in &first {
        if let Shape::Text(text) = &shape.shape
            && text.galley.text() == "Refresh"
            && left.contains(text.pos)
        {
            assert!(!text.galley.elided);
            assert!(text.visual_bounding_rect().right() <= left.right() - 4.0);
        }
    }
    let drawn = top.iter().filter(|title| title.starts_with("LAB_")).count();
    assert!(
        (10..35).contains(&drawn),
        "expected only visible rows, drew {drawn}"
    );
    assert!(labels(&first, app.results_rect.unwrap()).contains(&"Query Result"));
    render(&context, &mut app, mouse, -50000.0);
    let bottom = render(&context, &mut app, mouse, 0.0);
    let last = app.browser.objects[999].name.clone();
    assert!(
        labels(&bottom, left).contains(&last.as_str()),
        "cannot reach the last row"
    );
    for shape in &bottom {
        if let Shape::Text(text) = &shape.shape
            && text.galley.text() == last
        {
            assert!(text.visual_bounding_rect().right() <= left.right() - 16.0);
            assert!(text.visual_bounding_rect().bottom() <= shape.clip_rect.bottom());
        }
    }
    app.browser.filter = "lab_000".into();
    let filtered = render(&context, &mut app, mouse, 0.0);
    assert!(
        labels(&filtered, left).contains(&app.browser.objects[0].name.as_str()),
        "a shorter filter must show the first match immediately"
    );
    app.browser.filter = "absent_table".into();
    let empty = render(&context, &mut app, mouse, 0.0);
    assert!(labels(&empty, left).contains(&"No matching objects."));
    app.browser.filter.clear();
    let restored = render(&context, &mut app, mouse, 0.0);
    assert!(labels(&restored, left).contains(&app.browser.objects[0].name.as_str()));
}

#[test]
fn scroll_and_filter_a_thousand_tables_without_losing_the_first_match() {
    for (dark, scale) in [(false, 1.0), (true, 1.0), (false, 1.25), (true, 1.5)] {
        let objects = (1..=1000)
            .map(|i| table(&format!("LAB_{i:04}_LONG_TABLE_NAME_FOR_SCROLLING")))
            .collect();
        exercise_list(objects, dark, scale);
    }
}

#[derive(serde::Deserialize)]
pub(super) struct ExportedTable {
    pub(super) name: String,
    pub(super) columns: Vec<ExportedColumn>,
}

#[derive(serde::Deserialize)]
pub(super) struct ExportedColumn {
    name: String,
    data_type: String,
    nullable: bool,
}

pub(super) fn catalog() -> Vec<ExportedTable> {
    if let Some(path) = std::env::var_os("SQLTOOLS_TEST_UI_CATALOG") {
        return serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    }
    // Match the disposable catalog's 5,960 columns, including the wide last table.
    (1..=1000)
        .map(|i| {
            let count = match i {
                1..=87 => 5,
                1000 => 53,
                _ => 6,
            };
            ExportedTable {
                name: format!("LAB_{i:04}_TABLE"),
                columns: (1..=count)
                    .map(|column| ExportedColumn {
                        name: format!("COLUMN_{column:02}"),
                        data_type: "VARCHAR2".into(),
                        nullable: column > 1,
                    })
                    .collect(),
            }
        })
        .collect()
}

#[test]
fn exported_catalog_scrolls_independently_from_the_wide_table_and_results() {
    let tables = catalog();
    assert_eq!(tables.iter().map(|t| t.columns.len()).sum::<usize>(), 5960);
    let objects: Vec<_> = tables.iter().map(|t| table(&t.name)).collect();
    exercise_list(objects.clone(), false, 1.0);
    exercise_list(objects.clone(), true, 1.0);
    let last = tables.last().unwrap();
    assert_eq!(last.columns.len(), 53);
    let grid = Grid {
        title: "Columns".into(),
        columns: ["COLUMN_NAME", "DATA_TYPE", "NULLABLE"]
            .map(|name| oracle::Column {
                name: name.into(),
                data_type: "VARCHAR2".into(),
            })
            .to_vec(),
        rows: last
            .columns
            .iter()
            .map(|column| {
                vec![
                    Cell::Text(column.name.clone()),
                    Cell::Text(column.data_type.clone()),
                    Cell::Text(if column.nullable { "Y" } else { "N" }.into()),
                ]
            })
            .collect(),
        more: None,
    };
    let context = Context::default();
    let mut app = App::initialize(&context, None, Vec::new());
    app.preferences.settings.classic_layout = true;
    app.session.connection = Some("Offline UI test".into());
    app.present_side_tab(SideTab::Objects);
    app.browser.schema = "LAB".into();
    app.browser.replace_objects(objects);
    app.browser.set_details(ObjectDetails {
        object: table(&last.name),
        properties: Vec::new(),
        package_members: Vec::new(),
        sections: vec![grid.clone()],
        source: String::new(),
    });
    app.document_mut().results.add_grid(grid, None, None);
    let mouse = pos2(962.0, 386.0);
    render(&context, &mut app, mouse, 0.0);
    let initial = render(&context, &mut app, mouse, 0.0);
    let right = app.viewer_rect.unwrap();
    let first_column = last.columns.first().unwrap().name.as_str();
    let last_column = last.columns.last().unwrap().name.as_str();
    assert!(labels(&initial, right).contains(&first_column));
    render(&context, &mut app, mouse, -50000.0);
    let scrolled = render(&context, &mut app, mouse, 0.0);
    assert!(labels(&scrolled, right).contains(&last_column));
    assert!(labels(&scrolled, app.browser_rect.unwrap()).contains(&tables[0].name.as_str()));
    assert!(labels(&scrolled, app.results_rect.unwrap()).contains(&first_column));
}

#[test]
fn file_panel_scrolls_to_the_last_worksheet_and_back() {
    let first = "LAB_0001_CLIENTES.sql";
    let last = "LAB_1000_PEDIDOS_COM_DESCRICAO.sql";
    let temp;
    let dir = if let Some(path) = std::env::var_os("SQLTOOLS_TEST_UI_FILES") {
        PathBuf::from(path)
    } else {
        temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        std::fs::write(dir.join(first), "").unwrap();
        for i in 2..1000 {
            std::fs::write(dir.join(format!("LAB_{i:04}.sql")), "").unwrap();
        }
        std::fs::write(dir.join(last), "").unwrap();
        dir.to_owned()
    };
    let context = Context::default();
    let mut app = App::initialize(&context, None, vec![dir.join(first)]);
    app.preferences.settings.classic_layout = true;
    app.present_side_tab(SideTab::Files);
    let mouse = pos2(75.0, 360.0);
    let start = std::time::Instant::now();
    while app.browser.folder.is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "folder did not load"
        );
        render(&context, &mut app, mouse, 0.0);
        std::thread::yield_now();
    }
    let left = app.browser_rect.unwrap();
    for (scroll, title) in [(0.0, first), (-50000.0, last), (50000.0, first)] {
        render(&context, &mut app, mouse, scroll);
        let frame = render(&context, &mut app, mouse, 0.0);
        assert!(labels(&frame, left).contains(&title), "missing {title}");
        for shape in &frame {
            if let Shape::Text(text) = &shape.shape
                && text.galley.text() == title
                && left.contains(text.pos)
            {
                let bounds = text.visual_bounding_rect();
                assert!(
                    shape.clip_rect.contains_rect(bounds),
                    "{bounds:?} outside {:?}",
                    shape.clip_rect
                );
                assert!(bounds.right() <= left.right() - 16.0);
            }
        }
    }
}

#[test]
fn filtered_indices_are_reused_until_the_schema_or_filter_changes() {
    let mut browser = Browser::default();
    browser.replace_objects(vec![table("A"), table("São Paulo"), table("B")]);
    browser.filter = " chão ".into();
    assert!(browser.update_object_filter());
    assert!(browser.visible_objects.is_empty());
    browser.filter = " são ".into();
    assert!(browser.update_object_filter());
    assert_eq!(&*browser.visible_objects, &[1]);
    let first = Arc::clone(&browser.visible_objects);
    assert!(!browser.update_object_filter());
    assert!(Arc::ptr_eq(&first, &browser.visible_objects));
    browser.selected.insert(1);
    browser.replace_objects(vec![table("SÃO")]);
    assert!(browser.update_object_filter());
    assert_eq!(&*browser.visible_objects, &[0]);
    assert!(browser.selected.is_empty());
}

#[test]
fn classic_sidebar_tabs_fit_on_one_row_with_space_for_the_full_labels() {
    let context = Context::default();
    let mut app = App::initialize(&context, None, Vec::new());
    app.preferences.settings.classic_layout = true;
    render(&context, &mut app, Pos2::ZERO, 0.0);
    let frame = render(&context, &mut app, Pos2::ZERO, 0.0);
    let left = app.browser_rect.unwrap();
    assert_eq!(left.width(), 200.0);
    assert_eq!(app.viewer_rect.unwrap().width(), 200.0);
    let buttons = ["Objects", "Outline", "Files", "Open Files"].map(|title| {
        frame
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == title && left.contains(t.pos) => {
                    assert!(!t.galley.elided, "{title}");
                    Some(t.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {title}"))
    });
    assert!(
        buttons
            .windows(2)
            .all(|b| b[0].right() < b[1].left() && (b[0].center().y - b[1].center().y).abs() < 3.0)
    );
}
