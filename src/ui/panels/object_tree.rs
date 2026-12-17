use eframe::egui::{self, RichText, Ui};

use crate::{
    oracle::{Cell, Grid, ObjectDetails},
    script,
};

use super::{super::theme::Icons, show_package_members};

pub(super) enum TreeAction {
    Insert(String),
    Column(String),
    Section(usize),
}

pub(super) fn alphabetical_order(grid: &Grid) -> Vec<usize> {
    let fields = ColumnFields::new(grid);
    let mut order: Vec<_> = (0..grid.rows.len()).collect();
    order.sort_by_cached_key(|&index| {
        fields
            .name(&grid.rows[index])
            .unwrap_or_default()
            .to_uppercase()
    });
    order
}

pub(super) fn show(
    ui: &mut Ui,
    icons: &Icons,
    details: &ObjectDetails,
    order: Option<&[usize]>,
) -> Option<TreeAction> {
    let object = &details.object;
    ui.spacing_mut().item_spacing.y = 1.0;
    ui.spacing_mut().button_padding = egui::vec2(3.0, 1.0);
    egui::ScrollArea::both()
        .id_salt(("object-tree", &object.owner, &object.name, &object.kind))
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(4, 2))
                .show(ui, |ui| tree_contents(ui, icons, details, order))
                .inner
        })
        .inner
}

fn tree_contents(
    ui: &mut Ui,
    icons: &Icons,
    details: &ObjectDetails,
    order: Option<&[usize]>,
) -> Option<TreeAction> {
    let object = &details.object;
    let mut action = None;
    let root = egui::CollapsingHeader::new(
        RichText::new(format!("{}.{}", object.owner, object.name)).strong(),
    )
    .id_salt((&object.owner, &object.name, &object.kind))
    .default_open(true)
    .show(ui, |ui| {
        if !details.package_members.is_empty() {
            egui::CollapsingHeader::new("Package Members")
                .default_open(true)
                .show(ui, |ui| show_package_members(ui, details));
        }
        for (index, grid) in details.sections.iter().enumerate() {
            ui.push_id(index, |ui| {
                if grid.title == "Columns" {
                    let fields = ColumnFields::new(grid);
                    let order = order.filter(|indices| indices.len() == grid.rows.len());
                    for position in 0..grid.rows.len() {
                        let index = order.map_or(position, |indices| indices[position]);
                        let row = &grid.rows[index];
                        let Some(name) = fields.name(row) else {
                            continue;
                        };
                        ui.push_id(index, |ui| {
                            let detail = fields.definition(row);
                            let icon = icons.object("TABLE", ui.visuals().dark_mode);
                            if leaf(ui, icon, name, &detail, true) {
                                action = Some(TreeAction::Column(name.to_owned()));
                            }
                        });
                    }
                } else {
                    let item = egui::CollapsingHeader::new(&grid.title).show(ui, |ui| {
                        let label = display_field(grid);
                        for (index, row) in grid.rows.iter().enumerate() {
                            let Some(title) = cell(row, label) else {
                                continue;
                            };
                            ui.push_id(index, |ui| {
                                let detail = row
                                    .iter()
                                    .enumerate()
                                    .filter(|(index, _)| Some(*index) != label)
                                    .filter_map(|(_, value)| {
                                        let text = value.text();
                                        (!text.is_empty() && !matches!(value, Cell::Null))
                                            .then_some(text)
                                    })
                                    .take(2)
                                    .collect::<Vec<_>>()
                                    .join("  ");
                                leaf(ui, None, title, &detail, false);
                            });
                        }
                    });
                    item.header_response.context_menu(|ui| {
                        if ui.button("Show Details").clicked() {
                            action = Some(TreeAction::Section(index));
                            ui.close();
                        }
                    });
                }
            });
        }
    });
    root.header_response.context_menu(|ui| {
        if ui.button("Insert at Cursor").clicked() {
            action = Some(TreeAction::Insert(object.identifier()));
            ui.close();
        }
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(object.identifier());
            ui.close();
        }
    });
    action
}

fn leaf(
    ui: &mut Ui,
    icon: Option<egui::Image<'static>>,
    title: &str,
    detail: &str,
    insertable: bool,
) -> bool {
    let button = icon.map_or_else(
        || egui::Button::new(title),
        |icon| egui::Button::image_and_text(icon, title),
    );
    let mut insert = false;
    ui.horizontal(|ui| {
        let response = ui.add(button.frame(false));
        if insertable
            && (response.double_clicked()
                || (response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Space))))
        {
            insert = true;
        }
        response.context_menu(|ui| {
            if insertable && ui.button("Insert at Cursor").clicked() {
                insert = true;
                ui.close();
            }
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(title.to_owned());
                ui.close();
            }
        });
        if !detail.is_empty() {
            ui.label(RichText::new(detail).weak());
        }
    });
    insert
}

#[derive(Default)]
struct ColumnFields {
    name: Option<usize>,
    data_type: Option<usize>,
    length: Option<usize>,
    char_length: Option<usize>,
    char_used: Option<usize>,
    precision: Option<usize>,
    scale: Option<usize>,
    nullable: Option<usize>,
}

impl ColumnFields {
    fn new(grid: &Grid) -> Self {
        let index = |name| {
            grid.columns
                .iter()
                .position(|column| column.name.eq_ignore_ascii_case(name))
        };
        Self {
            name: index("COLUMN_NAME"),
            data_type: index("DATA_TYPE"),
            length: index("DATA_LENGTH"),
            char_length: index("CHAR_LENGTH"),
            char_used: index("CHAR_USED"),
            precision: index("DATA_PRECISION"),
            scale: index("DATA_SCALE"),
            nullable: index("NULLABLE"),
        }
    }

    fn name<'a>(&self, row: &'a [Cell]) -> Option<&'a str> {
        cell(row, self.name)
    }

    fn definition(&self, row: &[Cell]) -> String {
        let kind = cell(row, self.data_type).unwrap_or_default();
        let precision = cell(row, self.precision);
        let scale = cell(row, self.scale);
        let length = cell(row, self.length);
        let mut output = match (kind, precision, scale) {
            ("NUMBER", Some(precision), Some(scale)) => format!("number({precision},{scale})"),
            ("NUMBER", Some(precision), None) => format!("number({precision})"),
            ("NUMBER", None, Some(scale)) => format!("number(*,{scale})"),
            ("CHAR" | "VARCHAR2", _, _) if cell(row, self.char_used) == Some("C") => {
                cell(row, self.char_length).map_or_else(
                    || kind.to_ascii_lowercase(),
                    |size| format!("{}({size} char)", kind.to_ascii_lowercase()),
                )
            }
            ("CHAR" | "VARCHAR2" | "NCHAR" | "NVARCHAR2" | "RAW", _, _) => {
                let size = if kind.starts_with('N') {
                    cell(row, self.char_length)
                } else {
                    length
                };
                size.map_or_else(
                    || kind.to_ascii_lowercase(),
                    |size| format!("{}({size})", kind.to_ascii_lowercase()),
                )
            }
            _ => kind.to_ascii_lowercase(),
        };
        if cell(row, self.nullable) == Some("N") {
            output.push_str(" not null");
        }
        output
    }
}

fn cell(row: &[Cell], index: Option<usize>) -> Option<&str> {
    let value = row.get(index?)?;
    (!matches!(value, Cell::Null))
        .then(|| value.text())
        .filter(|text| !text.is_empty())
}

fn display_field(grid: &Grid) -> Option<usize> {
    [
        "CONSTRAINT_NAME",
        "INDEX_NAME",
        "TRIGGER_NAME",
        "PARTITION_NAME",
        "SUBPARTITION_NAME",
        "REFERENCED_NAME",
        "OBJECT_NAME",
        "ATTRIBUTE_NAME",
        "COLUMN_NAME",
        "NAME",
        "GRANTEE",
    ]
    .into_iter()
    .find_map(|field| {
        grid.columns
            .iter()
            .position(|column| column.name.eq_ignore_ascii_case(field))
    })
    .or((!grid.columns.is_empty()).then_some(0))
}

pub(super) fn column_insertion(
    name: &str,
    source: &str,
    selection: std::ops::Range<usize>,
) -> String {
    let column = sql_identifier(name);
    if !selection.is_empty() {
        return column;
    }
    let (left, right) = source.split_at(selection.start);
    // Mirror the list separator at the caret so another insert can follow it.
    if left.ends_with(", ") {
        return format!("{column}, ");
    }
    if left.ends_with(',') {
        return format!("{column},");
    }
    if right.starts_with(" ,") {
        return format!(" ,{column}");
    }
    if right.starts_with(", ") {
        return format!(", {column}");
    }
    if right.starts_with(',') {
        return format!(",{column}");
    }
    let identifier = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$' | '#' | '"');
    let before = if left.ends_with(identifier) { " " } else { "" };
    let after = if right.starts_with(identifier) {
        " "
    } else {
        ""
    };
    format!("{before}{column}{after}")
}

fn sql_identifier(name: &str) -> String {
    if name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
        && name.bytes().all(|byte| {
            byte.is_ascii_uppercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'$' | b'#')
        })
        && !script::is_keyword(name)
    {
        name.to_owned()
    } else {
        crate::oracle::quote_identifier(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::Column;

    #[test]
    fn alphabetical_view_leaves_the_original_table_and_tied_column_names_in_order() {
        let grid = Grid {
            title: "Columns".into(),
            columns: vec![Column {
                name: "COLUMN_NAME".into(),
                data_type: "VARCHAR2".into(),
            }],
            rows: ["ZIP", "id", "ID", "City"]
                .map(|name| vec![Cell::Text(name.into())])
                .into(),
            more: None,
        };
        assert_eq!(alphabetical_order(&grid), [3, 1, 2, 0]);
        assert_eq!(grid.rows[0][0].text(), "ZIP");
    }

    #[test]
    fn column_labels_use_dictionary_precision_character_lengths_and_sql_names() {
        let grid = Grid {
            title: "Columns".into(),
            columns: [
                "COLUMN_NAME",
                "DATA_TYPE",
                "DATA_LENGTH",
                "CHAR_LENGTH",
                "CHAR_USED",
                "DATA_PRECISION",
                "DATA_SCALE",
                "NULLABLE",
            ]
            .into_iter()
            .map(|name| Column {
                name: name.into(),
                data_type: String::new(),
            })
            .collect(),
            rows: Vec::new(),
            more: None,
        };
        let fields = ColumnFields::new(&grid);
        let row = [
            Cell::Text("Mixed Column".into()),
            Cell::Text("VARCHAR2".into()),
            Cell::Number("40".into()),
            Cell::Number("10".into()),
            Cell::Text("C".into()),
            Cell::Null,
            Cell::Null,
            Cell::Text("N".into()),
        ];
        assert_eq!(fields.name(&row), Some("Mixed Column"));
        assert_eq!(fields.definition(&row), "varchar2(10 char) not null");
        assert_eq!(sql_identifier("Mixed Column"), "\"Mixed Column\"");
        assert_eq!(sql_identifier("EMP_ID"), "EMP_ID");
        assert_eq!(sql_identifier("FROM"), "\"FROM\"");
    }
}
