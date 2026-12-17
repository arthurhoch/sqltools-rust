use super::{
    App, OutputOptions, egui, grid_options, grid_style::color, query_grid::format::MONTHS,
};
use crate::{
    oracle::FieldCase,
    workspace::grid::{Appearance, Face, GridSettings, HistoryAction},
};
use egui::{Color32, Ui, vec2};
use time::OffsetDateTime;

const PAGES: [&str; 6] = [
    "Data Grid",
    "Column Formats",
    "Data Grid Export",
    "CSV / XML",
    "History",
    "Font and Color",
];
const PANELS: [&str; 5] = [
    "Data Grid",
    "Statistics",
    "Output",
    "History",
    "Bind Variables",
];

#[derive(Default)]
pub(in crate::ui) struct GridDialog {
    page: usize,
    panel: usize,
    draft: Option<Draft>,
}

struct Draft {
    grid: GridSettings,
    output: OutputOptions,
    rows: usize,
    value: bool,
    persistent: bool,
    csv: [String; 3],
}

impl App {
    pub(in crate::ui) fn grid_settings_dialog(&mut self, ctx: &egui::Context) {
        if !self.grid_settings_open {
            return;
        }
        if self.grid_dialog.draft.is_none() {
            self.grid_dialog.draft = Some(Draft {
                grid: self.preferences.settings.grid.clone(),
                output: self.grid_output_options(),
                rows: self.preferences.settings.row_limit,
                value: self.document().results.query_grid.show_value,
                persistent: self.preferences.settings.keep_history,
                csv: csv_controls(&self.preferences.settings.grid),
            });
        }
        let GridDialog { page, panel, draft } = &mut self.grid_dialog;
        let Some(d) = draft else {
            return;
        };
        let mut ok = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("grid-settings"))
            .backdrop_color(Color32::from_black_alpha(24))
            .show(ctx, |ui| {
                let width = (ctx.content_rect().width() - 36.0).clamp(240.0, 632.0);
                let height = (ctx.content_rect().height() - 130.0).clamp(100.0, 355.0);
                ui.set_width(width);
                ui.heading("Grid Settings");
                ui.separator();
                let wide = width >= 520.0;
                if !wide {
                    egui::ComboBox::from_id_salt("page")
                        .selected_text(PAGES[*page])
                        .show_ui(ui, |ui| {
                            for (i, title) in PAGES.iter().enumerate() {
                                ui.selectable_value(page, i, *title);
                            }
                        });
                }
                ui.horizontal_top(|ui| {
                    // A vertical separator otherwise expands to the full modal height
                    // and pushes the footer farther down on every layout pass.
                    ui.set_height(height);
                    if wide {
                        ui.vertical(|ui| {
                            ui.set_width(142.0);
                            for (i, title) in PAGES.iter().enumerate() {
                                if ui
                                    .add_sized(
                                        [142.0, 25.0],
                                        egui::Button::selectable(*page == i, *title),
                                    )
                                    .clicked()
                                {
                                    *page = i;
                                }
                            }
                        });
                        ui.separator();
                    }
                    let available = ui.available_width();
                    ui.vertical(|ui| {
                        ui.set_width(available);
                        ui.set_min_height(height);
                        egui::ScrollArea::both()
                            .id_salt(("options", *page))
                            .max_height(height)
                            .show(ui, |ui| {
                                ui.set_min_width((available - 20.0).max(310.0));
                                ui.strong(PAGES[*page]);
                                ui.separator();
                                ui.spacing_mut().item_spacing.y = 5.0;
                                match *page {
                                    0 => data_grid(ui, d),
                                    1 => formats(ui, &mut d.grid),
                                    2 => export(ui, d),
                                    3 => delimited(ui, d),
                                    4 => history(ui, d),
                                    _ => appearance(ui, d, panel),
                                }
                            });
                    });
                });
                ui.separator();
                let valid = if d.csv.iter().all(|v| v.chars().count() == 1) {
                    d.grid.export.validate()
                } else {
                    Err("Enter one character in each CSV separator, quote and escape field.")
                };
                if let Err(reason) = valid {
                    ui.colored_label(ui.visuals().error_fg_color, reason);
                }
                ui.horizontal(|ui| {
                    if ui.button("Reset page").clicked() {
                        let defaults = GridSettings::default();
                        match *page {
                            0 => {
                                d.rows = 1000;
                                d.value = false;
                                d.grid = GridSettings {
                                    masks: d.grid.masks.clone(),
                                    null: d.grid.null.clone(),
                                    filename: d.grid.filename.clone(),
                                    export: d.grid.export.clone(),
                                    history: d.grid.history.clone(),
                                    appearance: d.grid.appearance,
                                    ..defaults
                                };
                                d.grid.export.lowercase = false;
                            }
                            1 => {
                                d.grid.masks = defaults.masks;
                                d.grid.null = defaults.null;
                            }
                            2 => {
                                d.grid.filename = defaults.filename;
                                d.output = OutputOptions {
                                    format: Default::default(),
                                    headers: true,
                                };
                            }
                            3 => {
                                let lower = d.grid.export.lowercase;
                                d.grid.export = defaults.export;
                                d.grid.export.lowercase = lower;
                                d.csv = csv_controls(&d.grid);
                            }
                            4 => {
                                d.grid.history = defaults.history;
                                d.persistent = false;
                            }
                            _ => d.grid.appearance[*panel] = Appearance::default(),
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        cancel = ui
                            .add_sized([76.0, 23.0], egui::Button::new("Cancel"))
                            .clicked();
                        ok = ui
                            .add_enabled(
                                valid.is_ok(),
                                egui::Button::new("OK").min_size(vec2(76.0, 23.0)),
                            )
                            .clicked();
                    });
                });
                #[cfg(test)]
                ui.ctx().data_mut(|data| {
                    data.insert_temp(egui::Id::unique("grid-dialog-size"), ui.min_size())
                });
            });
        if ok || cancel || modal.should_close() {
            self.grid_settings_open = false;
            if let Some(d) = draft.take()
                && ok
            {
                self.preferences.settings.grid = d.grid;
                self.preferences.settings.row_limit = d.rows;
                self.preferences.settings.keep_history = d.persistent;
                self.document_mut().results.query_grid.show_value = d.value;
                self.save_grid_options(d.output, true);
            }
        }
    }
}

fn amount(ui: &mut Ui, name: &str, value: &mut usize, range: std::ops::RangeInclusive<usize>) {
    ui.label(name);
    ui.add(egui::DragValue::new(value).range(range));
    ui.end_row();
}
fn data_grid(ui: &mut Ui, d: &mut Draft) {
    let s = &mut d.grid;
    egui::Grid::new("fetch")
        .spacing([18.0, 5.0])
        .show(ui, |ui| {
            amount(ui, "Row prefetch (rows per fetch)", &mut d.rows, 10..=10000);
            amount(
                ui,
                "Max eager LOB fetch size",
                &mut s.lob.eager_limit,
                255..=1_048_576,
            );
            amount(ui, "BLOB hex bytes per line", &mut s.hex_bytes, 1..=512);
            amount(
                ui,
                "Max column length for auto fit",
                &mut s.max_column,
                1..=255,
            );
            amount(ui, "Multi line limit", &mut s.lines, 1..=16);
        });
    ui.weak("Larger LOBs load on demand. Fetch settings apply to the next query.");
    ui.checkbox(&mut s.lob.skip, "Disable LOB fetching");
    ui.checkbox(&mut s.show_hex, "Show binary values in hexadecimal");
    ui.checkbox(&mut s.narrow, "Auto fit can shrink below header width");
    ui.checkbox(
        &mut s.remember_width,
        "Remember manual column widths in this worksheet",
    );
    ui.checkbox(&mut s.export.lowercase, "Headers in lowercase");
    ui.checkbox(&mut s.wrap, "Wrap around cursor");
    ui.checkbox(&mut d.value, "Show current cell value");
}
fn field(ui: &mut Ui, label: &str, value: &mut String, n: usize) {
    ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .char_limit(n)
            .desired_width(if n == 1 { 38.0 } else { 220.0 }),
    );
    ui.end_row();
}
fn formats(ui: &mut Ui, s: &mut GridSettings) {
    let m = &mut s.masks;
    egui::Grid::new("column-formats")
        .spacing([9.0, 6.0])
        .show(ui, |ui| {
            for (name, mask, presets) in [
                (
                    "Date",
                    &mut m.date,
                    ["DD/MM/YYYY", "DD-MON-YYYY", "YYYY-MM-DD HH24:MI:SS"],
                ),
                ("Time", &mut m.time, ["HH24:MI:SS", "HH24:MI", "HH:MI AM"]),
                (
                    "Timestamp",
                    &mut m.timestamp,
                    [
                        "DD/MM/YYYY HH24:MI:SS",
                        "YYYY-MM-DD HH24:MI:SS.FF3",
                        "DD-MON-YY HH24:MI:SS.FF6",
                    ],
                ),
                (
                    "Timestamp with TZ",
                    &mut m.timestamp_tz,
                    [
                        "DD/MM/YYYY HH24:MI:SS TZH:TZM",
                        "YYYY-MM-DD HH24:MI:SS.FF3 TZH:TZM",
                        "HH24:MI TZH:TZM",
                    ],
                ),
                (
                    "Number",
                    &mut m.number,
                    ["FM999G999G990D00", "9999990.00", "000000"],
                ),
            ] {
                ui.label(name);
                ui.add(
                    egui::TextEdit::singleline(mask)
                        .desired_width(220.0)
                        .char_limit(128)
                        .hint_text("As received"),
                );
                ui.menu_button("▼", |ui| {
                    for val in std::iter::once("").chain(presets) {
                        if ui
                            .button(if val.is_empty() { "As received" } else { val })
                            .clicked()
                        {
                            *mask = val.into();
                            ui.close();
                        }
                    }
                });
                ui.end_row();
            }
            field(ui, "NULL representation", &mut s.null, 255);
        });
    ui.separator();
    ui.label("Preview");
    use crate::oracle::Cell;
    for (name, cell) in [
        ("DATE", Cell::Text("2026-12-17T15:08:04".into())),
        (
            "TIMESTAMP WITH TIME ZONE",
            Cell::Text("2026-12-17T15:08:04.123456789Z".into()),
        ),
        ("NUMBER", Cell::Number("12345.678".into())),
        ("NULL", Cell::Null),
    ] {
        ui.label(format!(
            "{name}    {}",
            super::query_grid::format::display(s, &cell, name)
        ));
    }
    ui.weak("Display only. Blank or unsupported masks keep the original value.");
}
fn export(ui: &mut Ui, d: &mut Draft) {
    grid_options(ui, &mut d.output);
    ui.separator();
    ui.label("Filename template");
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut d.grid.filename)
                .desired_width(246.0)
                .char_limit(145),
        );
        ui.menu_button("Insert field", |ui| {
            for key in [
                "&script", "&n", "&dd", "&mm", "&month", "&mon", "&yyyy", "&yy", "&hh24", "&hh12",
                "&am", "&mi", "&ss",
            ] {
                if ui.button(key).clicked() {
                    d.grid.filename.push_str(key);
                    ui.close();
                }
            }
        });
    });
    ui.label(filename(
        &d.grid.filename,
        "Script 1.sql",
        1,
        d.output.format.extension(),
    ));
    ui.weak("Hold Shift while copying or exporting to choose options for one operation.");
}
fn csv_controls(s: &GridSettings) -> [String; 3] {
    [s.export.delimiter, s.export.quote, s.export.escape].map(|c| c.to_string())
}
fn delimited(ui: &mut Ui, d: &mut Draft) {
    let o = &mut d.grid.export;
    egui::Grid::new("csv").show(ui, |ui| {
        for ((label, c), text) in [
            ("Separator", &mut o.delimiter),
            ("Quote", &mut o.quote),
            ("Quote escape", &mut o.escape),
        ]
        .into_iter()
        .zip(&mut d.csv)
        {
            ui.label(label);
            if ui
                .add(
                    egui::TextEdit::singleline(text)
                        .char_limit(1)
                        .desired_width(38.0),
                )
                .changed()
                && let Some(last) = text.chars().next()
            {
                *c = last;
            }
            ui.end_row();
        }
        field(ui, "Text prefix", &mut o.prefix, 1);
    });
    ui.weak("The quick CSV viewer uses standard CSV with UTF-8 BOM.");
    ui.separator();
    egui::Grid::new("xml").show(ui, |ui| {
        field(ui, "XML root element", &mut o.xml_root, 128);
        field(ui, "Record element", &mut o.xml_record, 128);
    });
    ui.horizontal_wrapped(|ui| {
        ui.radio_value(&mut o.field_case, FieldCase::Header, "As in grid header");
        ui.radio_value(&mut o.field_case, FieldCase::Lower, "Lowercase");
        ui.radio_value(&mut o.field_case, FieldCase::Upper, "Uppercase");
    });
}
fn history(ui: &mut Ui, d: &mut Draft) {
    let h = &mut d.grid.history;
    ui.checkbox(&mut h.enabled, "Enable history");
    ui.label("On double-click");
    for (action, name) in [
        (HistoryAction::Worksheet, "Open new worksheet"),
        (HistoryAction::Copy, "Copy to clipboard"),
        (HistoryAction::Paste, "Paste at cursor"),
        (HistoryAction::Replace, "Replace editor content"),
    ] {
        ui.radio_value(&mut h.action, action, name);
    }
    ui.checkbox(&mut h.select, "Keep selection after paste");
    egui::Grid::new("limits").show(ui, |ui| {
        amount(ui, "Number of statements", &mut h.count, 1..=100000);
        amount(ui, "Memory (KiB)", &mut h.kilobytes, 1..=1048576);
    });
    ui.checkbox(&mut h.valid_only, "Valid statements only");
    ui.checkbox(&mut h.distinct, "Remove duplicate entries");
    ui.checkbox(&mut h.global, "Global history");
    ui.add_enabled(
        h.global,
        egui::Checkbox::new(&mut d.persistent, "Save global history between sessions"),
    );
    ui.weak("Worksheet history stays in memory. Login commands are excluded.");
}
fn appearance(ui: &mut Ui, d: &mut Draft, panel: &mut usize) {
    egui::ComboBox::from_id_salt("panel")
        .selected_text(PANELS[*panel])
        .show_ui(ui, |ui| {
            for (i, name) in PANELS.iter().enumerate() {
                ui.selectable_value(panel, i, *name);
            }
        });
    let a = &mut d.grid.appearance[*panel];
    let faces = [
        (Face::Default, "Default"),
        (Face::Verdana, "Verdana"),
        (Face::Tahoma, "Tahoma"),
        (Face::Courier, "Courier New"),
        (Face::Consolas, "Consolas"),
        (Face::Segoe, "Segoe UI"),
        (Face::Sans, "Microsoft Sans Serif"),
    ];
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("font")
            .selected_text(faces.iter().find(|(id, _)| *id == a.face).unwrap().1)
            .show_ui(ui, |ui| {
                for (face, name) in faces {
                    ui.selectable_value(&mut a.face, face, name);
                }
            });
        let mut size = if a.size == 0 { 8 } else { a.size };
        if ui
            .add(egui::DragValue::new(&mut size).range(6..=32).suffix(" pt"))
            .changed()
        {
            a.size = size;
        }
        ui.checkbox(&mut a.bold, "Bold");
        ui.checkbox(&mut a.italic, "Italic");
        ui.checkbox(&mut a.underline, "Underline");
    });
    let v = ui.visuals().clone();
    egui::Grid::new("inks")
        .num_columns(4)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            for (i, (name, option, default)) in [
                ("Text", &mut a.foreground, v.text_color()),
                ("Background", &mut a.background, v.extreme_bg_color),
                ("Alternate", &mut a.alternate, v.faint_bg_color),
                ("NULL", &mut a.null, v.weak_text_color()),
                ("Header text", &mut a.header_text, v.text_color()),
                ("Header", &mut a.header, crate::ui::theme::CONTROL),
                ("Selected text", &mut a.selected_text, Color32::WHITE),
                ("Selection", &mut a.selected, crate::ui::theme::HIGHLIGHT),
                (
                    "Grid lines",
                    &mut a.lines,
                    v.widgets.noninteractive.bg_stroke.color,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                if i >= 2 && *panel != 0 {
                    break;
                }
                let mut custom = option.is_some();
                let mut rgb = color(*option, default).to_srgba_unmultiplied()[..3]
                    .try_into()
                    .unwrap();
                ui.checkbox(&mut custom, name);
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    custom = true;
                }
                *option = custom.then_some(rgb);
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    ui.separator();
    let ink = color(a.foreground, v.text_color());
    let bg = color(a.background, v.extreme_bg_color);
    let width = ui.available_width();
    for (text, fg, fill) in [
        ("São Paulo    123,45    AaBb  0123", ink, bg),
        (
            "Selected row",
            color(a.selected_text, Color32::WHITE),
            color(a.selected, crate::ui::theme::HIGHLIGHT),
        ),
    ] {
        egui::Frame::new()
            .inner_margin(3)
            .fill(fill)
            .show(ui, |ui| {
                ui.set_width((width - 6.0).max(1.0));
                ui.add(egui::Label::new(a.text(text, fg)).truncate());
            });
        if *panel != 0 {
            break;
        }
    }
}

pub(super) fn filename(template: &str, worksheet: &str, n: usize, extension: &str) -> String {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    let month = MONTHS[now.month() as usize - 1];
    let script = std::path::Path::new(worksheet)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Script");
    let mut name = template
        .replace("&yyyy", &format!("{:04}", now.year()))
        .replace("&yy", &format!("{:02}", now.year() % 100))
        .replace("&month", month)
        .replace("&mon", &month[..3])
        .replace("&mm", &format!("{:02}", now.month() as u8))
        .replace("&dd", &format!("{:02}", now.day()))
        .replace("&hh24", &format!("{:02}", now.hour()))
        .replace("&hh12", &format!("{:02}", (now.hour() + 11) % 12 + 1))
        .replace("&am", if now.hour() < 12 { "AM" } else { "PM" })
        .replace("&mi", &format!("{:02}", now.minute()))
        .replace("&ss", &format!("{:02}", now.second()))
        .replace("&n", &n.to_string())
        .replace("&script", script);
    name.retain(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(c));
    let name = name.trim_matches([' ', '.']);
    let name = if name.is_empty() { "results" } else { name };
    format!(
        "{}.{}",
        name.chars().take(160).collect::<String>(),
        extension
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_settings_pages_render_and_cancel_does_not_change_the_profile() {
        let ctx = egui::Context::default();
        let mut app = App::initialize(&ctx, None, vec![]);
        app.grid_settings_open = true;
        for page in (0..6).cycle().take(12) {
            app.grid_dialog.page = page;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(800.0, 600.0),
                    )),
                    ..Default::default()
                },
                |_| app.grid_settings_dialog(&ctx),
            );
            out.textures_delta.clear();
            assert!(app.grid_dialog.draft.is_some());
            let size = ctx
                .data(|data| data.get_temp::<egui::Vec2>(egui::Id::unique("grid-dialog-size")))
                .unwrap();
            assert!(size.y < 580.0 && size.x < 780.0, "page {page}: {size:?}");
        }
        app.grid_dialog.draft.as_mut().unwrap().grid.null = "missing".into();
        let mut out = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |_| app.grid_settings_dialog(&ctx),
        );
        out.textures_delta.clear();
        assert_eq!(app.preferences.settings.grid.null, "<null>");
        assert!(app.grid_dialog.draft.is_none());
    }
    #[test]
    fn template_is_a_basename_and_settings_round_trip() {
        assert_eq!(filename("../&script_&n", "a.sql", 3, "xml"), "a_3.xml");
        let mut prefs: crate::workspace::Preferences = serde_json::from_str("{}").unwrap();
        prefs.settings.grid.appearance[0].face = Face::Consolas;
        prefs.settings.grid.appearance[0].selected = Some([1, 2, 3]);
        prefs.settings.grid.masks.date = "DD/MM/YYYY".into();
        prefs.settings.grid.export.delimiter = ';';
        let loaded: crate::workspace::Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert!(loaded.settings.grid == prefs.settings.grid);
    }
}
