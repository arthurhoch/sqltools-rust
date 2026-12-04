use std::collections::BTreeMap;

use eframe::egui::{self, Align, Rect, Ui, UiBuilder, pos2, vec2};

use crate::{
    oracle::{Profile, Role, Target},
    workspace::ProfileActivity,
};

use super::{Click, ConnectDialog};

#[derive(Clone, Copy)]
pub(super) struct DialogLayout {
    pub width: f32,
    pub height: f32,
}

impl DialogLayout {
    pub(super) fn new(available: f32) -> Self {
        Self {
            width: (available - 25.0).clamp(405.0, 730.0),
            height: 394.0,
        }
    }

    pub(super) fn rect(self, body: Rect, left: f32, top: f32, width: f32, height: f32) -> Rect {
        // Keep the right-hand form and action buttons at their original dialog-unit widths.
        let offset = if left >= 318.0 {
            self.width - 730.0
        } else {
            0.0
        };
        let width = if left < 318.0 && width >= 290.0 {
            width * 1.5 + self.width - 730.0
        } else {
            width * 1.5
        };
        Rect::from_min_size(
            body.min + vec2(left * 1.5 + offset, top * 1.625),
            vec2(width, height * 1.625),
        )
    }

    pub(super) fn profile_area(self, body: Rect) -> Rect {
        self.rect(body, 7.0, 8.0, 306.0, 215.0)
    }
}

pub(super) fn profile_table(
    ui: &mut Ui,
    body: Rect,
    layout: DialogLayout,
    profiles: &[Profile],
    activity: &BTreeMap<String, ProfileActivity>,
    selected: Option<&str>,
) -> Option<(usize, bool)> {
    use egui_extras::{Column, TableBuilder};
    const HEADER_HEIGHT: f32 = 25.0;
    const ROW_HEIGHT: f32 = 26.0;
    let area = layout.profile_area(body);
    let focus = ui.interact(
        area,
        ui.make_persistent_id("oracle-profile-table-focus"),
        if profiles.is_empty() {
            egui::Sense::hover()
        } else {
            egui::Sense::focusable_noninteractive()
        },
    );
    let mut chosen = if focus.has_focus() {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                focus.id,
                egui::EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        ui.input_mut(|input| profile_key(input, profiles, selected))
    } else {
        None
    };
    ui.painter().rect(
        area,
        0.0,
        ui.visuals().extreme_bg_color,
        ui.visuals().window_stroke,
        egui::StrokeKind::Inside,
    );
    let table_area = area.shrink(1.0);
    let mut list = ui.new_child(
        UiBuilder::new()
            .id_salt("oracle-profile-list")
            .max_rect(table_area)
            .layout(egui::Layout::top_down(Align::Min)),
    );
    list.set_clip_rect(ui.clip_rect().intersect(table_area));
    list.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let details = table_area.width() >= 410.0;
    let width = table_area.width() - list.spacing().scroll.allocated_width();
    let (count_width, last_width) = (45.0, 104.0);
    let primary_width = if details {
        width - count_width - last_width
    } else {
        width
    };
    let header = Rect::from_min_size(table_area.min, vec2(table_area.width(), HEADER_HEIGHT));
    list.painter()
        .rect_filled(header, 0.0, list.visuals().faint_bg_color);
    list.painter().line_segment(
        [header.left_bottom(), header.right_bottom()],
        list.visuals().window_stroke,
    );
    let height = table_area.height() - HEADER_HEIGHT;
    let mut table = TableBuilder::new(&mut list)
        .id_salt("saved-profiles")
        .sense(egui::Sense::CLICK)
        .striped(true)
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::exact(primary_width * 0.27))
        .column(Column::exact(primary_width * 0.27))
        .column(Column::remainder().clip(true))
        .min_scrolled_height(height)
        .max_scroll_height(height);
    let headings = ["Tag", "User", "Destination", "Count", "Last usage"];
    let column_count = if details { headings.len() } else { 3 };
    if details {
        table = table
            .column(Column::exact(count_width))
            .column(Column::exact(last_width));
    }
    if let Some((index, false)) = chosen {
        table = table.scroll_to_row(index, None);
    }
    table
        .header(HEADER_HEIGHT, |mut header| {
            for &column in &headings[..column_count] {
                header.col(|ui| {
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(egui::RichText::new(column).strong()).selectable(false),
                    );
                });
            }
        })
        .body(|body| {
            body.rows(ROW_HEIGHT, profiles.len(), |mut row| {
                let index = row.index();
                let profile = &profiles[index];
                let destination = match profile.target {
                    Target::Tns if profile.database.trim_start().starts_with('(') => {
                        "TNS descriptor".into()
                    }
                    Target::Tns => profile.database.clone(),
                    _ if profile.port == 1521 => format!("{} @ {}", profile.database, profile.host),
                    _ => format!("{} @ {}:{}", profile.database, profile.host, profile.port),
                };
                let usage = activity.get(&profile.name);
                let count = usage.map_or_else(|| "0".into(), |usage| usage.count.to_string());
                let last = usage.map_or("—", |usage| {
                    usage.last_used.get(..16).unwrap_or(&usage.last_used)
                });
                row.set_selected(selected == Some(&profile.name));
                let fields = [
                    profile.name.as_str(),
                    &profile.username,
                    &destination,
                    &count,
                    last,
                ];
                for field in &fields[..column_count] {
                    row.col(|ui| {
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(*field).truncate().selectable(false));
                    });
                }
                let response = row.response();
                if response.clicked() || response.double_clicked() {
                    focus.request_focus();
                    chosen = Some((index, response.double_clicked()));
                }
            });
        });
    if profiles.is_empty() {
        let empty = Rect::from_min_max(pos2(area.left() + 9.0, header.bottom() + 8.0), area.max);
        ui.put(
            empty,
            egui::Label::new("No saved connections. Select New to add one.")
                .selectable(false)
                .wrap(),
        );
    }
    if focus.has_focus() {
        ui.painter().rect_stroke(
            area,
            0.0,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    chosen
}

fn profile_key(
    input: &mut egui::InputState,
    profiles: &[Profile],
    selected: Option<&str>,
) -> Option<(usize, bool)> {
    let last = profiles.len().checked_sub(1)?;
    let current = profiles
        .iter()
        .position(|profile| Some(profile.name.as_str()) == selected);
    for key in [
        egui::Key::ArrowDown,
        egui::Key::ArrowUp,
        egui::Key::Home,
        egui::Key::End,
        egui::Key::Enter,
    ] {
        if input.consume_key(egui::Modifiers::NONE, key) {
            return Some(match key {
                egui::Key::ArrowDown => (current.map_or(0, |index| (index + 1).min(last)), false),
                egui::Key::ArrowUp => {
                    (current.map_or(last, |index| index.saturating_sub(1)), false)
                }
                egui::Key::Home => (0, false),
                egui::Key::End => (last, false),
                _ => (current?, true),
            });
        }
    }
    None
}

pub(super) fn form(
    ui: &mut Ui,
    body: Rect,
    layout: DialogLayout,
    dialog: &mut ConnectDialog,
    saved: bool,
    ready: bool,
    allow_busy_login: bool,
) -> Option<Click> {
    let mut action = None;
    let field = |top| layout.rect(body, 365.0, top, 113.0, 12.0);
    let tag = text_field(ui, field(8.0), "Tag:", &mut dialog.profile.name, true);
    let user = text_field(ui, field(24.0), "User:", &mut dialog.profile.username, true);
    let mut submit = tag.lost_focus() || user.lost_focus();
    // Keep later tab stops stable when the password and Show controls change.
    ui.scope(|ui| {
        let mut password_rect = field(40.0);
        label(ui, password_rect, "Password:");
        let can_reveal = saved || !dialog.password.is_empty();
        if can_reveal {
            password_rect.max.x -= 45.0;
        }
        if let Some(password) = &dialog.revealed {
            ui.put(
                password_rect,
                egui::Label::new(password.as_str())
                    .truncate()
                    .selectable(false),
            )
            .on_hover_ui(|ui| {
                ui.set_max_width(380.0);
                ui.add(
                    egui::Label::new(egui::RichText::new(password.as_str()).monospace())
                        .wrap()
                        .selectable(false),
                );
            });
        } else {
            let response = ui.put(
                password_rect,
                egui::TextEdit::singleline(&mut *dialog.password)
                    .id(password_id())
                    .password(true)
                    .desired_width(password_rect.width())
                    .hint_text(if saved { "Saved password" } else { "" }),
            );
            submit |= response.lost_focus();
            dialog.dirty_password_undo |= response.changed();
        }
        if can_reveal {
            let show_rect = Rect::from_min_max(
                pos2(password_rect.right() + 3.0, password_rect.top()),
                field(40.0).max,
            );
            if ui
                .put(
                    show_rect,
                    egui::Button::new(if dialog.revealed.is_some() {
                        "Hide"
                    } else {
                        "Show"
                    }),
                )
                .clicked()
            {
                action = Some(Click::Reveal);
            }
        }
    });
    let copy_password = layout.rect(body, 322.0, 56.0, 73.0, 13.0);
    ui.add_enabled_ui(dialog.revealed.is_some(), |ui| {
        if ui
            .put(copy_password, egui::Button::new("Copy password"))
            .clicked()
        {
            action = Some(Click::CopyPassword);
        }
    });
    let copy_sqlplus = layout.rect(body, 399.0, 56.0, 79.0, 13.0);
    ui.add_enabled_ui(dialog.candidate().is_some(), |ui| {
        let hint = if dialog.revealed.is_some() {
            "Copy a CONNECT command for the SQL*Plus prompt, including the visible password when supported."
        } else {
            "Copy a CONNECT command for the SQL*Plus prompt. SQL*Plus will ask for the password."
        };
        if ui.put(copy_sqlplus, egui::Button::new("Copy SQL*Plus")).on_hover_text(hint).clicked() {
            action = Some(Click::CopySqlPlus);
        }
    });
    let previous_target = dialog.profile.target;
    let method = field(77.0);
    label(ui, method, "Connect by:");
    ui.scope_builder(UiBuilder::new().max_rect(method), |ui| {
        egui::ComboBox::from_id_salt("oracle-connection-target")
            .width(method.width())
            .selected_text(target_label(dialog.profile.target))
            .show_ui(ui, |ui| {
                for target in [Target::Tns, Target::Service, Target::Sid] {
                    ui.selectable_value(&mut dialog.profile.target, target, target_label(target));
                }
            });
    });
    if dialog.profile.target != previous_target {
        dialog.revealed = None;
    }
    match dialog.profile.target {
        Target::Tns => {
            submit |= text_field(ui, field(93.0), "TNS alias:", &mut dialog.tns, true).lost_focus();
        }
        target => {
            submit |=
                text_field(ui, field(93.0), "Host:", &mut dialog.profile.host, true).lost_focus();
            submit |=
                text_field(ui, field(109.0), "TCP Port:", &mut dialog.port, true).lost_focus();
            submit |= text_field(
                ui,
                field(125.0),
                if target == Target::Service {
                    "Service:"
                } else {
                    "SID:"
                },
                &mut dialog.direct_database,
                true,
            )
            .lost_focus();
        }
    }
    label(ui, field(142.0), "Mode:");
    let rect = field(142.0);
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        egui::ComboBox::from_id_salt("oracle-connection-mode")
            .width(rect.width())
            .selected_text(role_label(dialog.profile.role))
            .show_ui(ui, |ui| {
                for role in [Role::Normal, Role::Sysdba, Role::Sysoper] {
                    ui.selectable_value(&mut dialog.profile.role, role, role_label(role));
                }
            });
    });
    checkbox(ui, field(161.0), &mut dialog.profile.read_only, "Read Only");
    checkbox(
        ui,
        field(175.0),
        &mut dialog.profile.autocommit,
        "Autocommit",
    );
    if checkbox(ui, field(189.0), &mut dialog.remember, "Save password") {
        dialog.revealed = None;
    }
    let candidate = dialog.candidate();
    let valid = candidate.is_some();
    let can_save = candidate.is_some_and(|profile| !profile.name.is_empty());
    let updating = dialog.selected.is_some();
    for (x, y, name, click, enabled) in [
        (
            322.0,
            210.0,
            "Connect",
            Click::Connect,
            valid && (ready || allow_busy_login),
        ),
        (
            375.0,
            210.0,
            if updating { "Update" } else { "Save" },
            Click::Save,
            can_save,
        ),
        (428.0, 210.0, "Close", Click::Close, true),
        (322.0, 226.0, "Test", Click::Test, valid && ready),
        (375.0, 226.0, "Delete", Click::Delete, updating),
        (7.0, 226.0, "New", Click::New, true),
        (61.0, 226.0, "Import…", Click::Import, true),
        (
            115.0,
            226.0,
            "Save As…",
            Click::SaveAs,
            can_save && updating,
        ),
    ] {
        ui.add_enabled_ui(enabled, |ui| {
            if ui
                .put(layout.rect(body, x, y, 50.0, 14.0), egui::Button::new(name))
                .clicked()
            {
                action = Some(click);
            }
        });
    }
    if ui
        .put(
            layout.rect(body, 428.0, 226.0, 50.0, 14.0),
            egui::Button::new("Settings…"),
        )
        .clicked()
    {
        action = Some(Click::Settings);
    }
    action.or_else(|| {
        (submit
            && valid
            && (ready || allow_busy_login)
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)))
        .then_some(Click::Connect)
    })
}

pub(super) fn password_id() -> egui::Id {
    egui::Id::unique("oracle-connect-password")
}

fn label(ui: &mut Ui, field: Rect, title: &str) {
    let rect = Rect::from_min_max(
        pos2(field.left() - 74.0, field.top()),
        pos2(field.left() - 9.0, field.bottom()),
    );
    ui.scope_builder(
        UiBuilder::new()
            .id_salt(title)
            .max_rect(rect)
            .layout(egui::Layout::right_to_left(Align::Center)),
        |ui| ui.add(egui::Label::new(title).truncate()),
    );
}

fn checkbox(ui: &mut Ui, rect: Rect, value: &mut bool, title: &str) -> bool {
    ui.scope_builder(
        UiBuilder::new()
            .id_salt(title)
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(Align::Center)),
        |ui| ui.checkbox(value, title).changed(),
    )
    .inner
}

pub(super) fn text_field(
    ui: &mut Ui,
    rect: Rect,
    title: &str,
    value: &mut String,
    enabled: bool,
) -> egui::Response {
    label(ui, rect, title);
    ui.add_enabled_ui(enabled, |ui| {
        ui.put(
            rect,
            egui::TextEdit::singleline(value).desired_width(rect.width()),
        )
    })
    .inner
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::Normal => "Normal",
        Role::Sysdba => "SYSDBA",
        Role::Sysoper => "SYSOPER",
    }
}

fn target_label(target: Target) -> &'static str {
    match target {
        Target::Tns => "TNS alias",
        Target::Service => "Service name",
        Target::Sid => "SID",
    }
}
