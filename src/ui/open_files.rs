use std::{fs, path::Path};

use eframe::egui::{self, Button, Context, Id, Key, Modifiers, Sense, Ui};

use super::{Action, App, Document, editor::consume_exact_key};
use crate::workspace::LineEnding;

fn list_id() -> Id {
    Id::unique("open-files-list")
}

pub(super) fn focus(context: &Context) {
    context.memory_mut(|memory| memory.request_focus(list_id()));
}

impl App {
    pub(super) fn open_files_panel(&mut self, ui: &mut Ui) {
        let mut order: Vec<_> = (0..self.documents.len()).collect();
        order.sort_by_cached_key(|&index| self.documents[index].name().to_lowercase());
        let current = order.iter().position(|&index| index == self.active);
        let context = ui.ctx().clone();
        let navigation =
            read_navigation(&context).and_then(|key| navigation_row(key, current?, order.len()));
        let active = navigation.map_or(self.active, |row| order[row]);
        let row_height = ui.spacing().interact_size.y;

        let mut selection = navigation.map(|row| order[row]);
        let mut command = None;
        let scroll = egui::ScrollArea::vertical()
            .id_salt("open-files-scroll")
            .auto_shrink([false, false])
            .show_rows(ui, row_height, order.len(), |ui, rows| {
                if let Some(target) = navigation {
                    let stride = row_height + ui.spacing().item_spacing.y;
                    let offset = (target as f32 - rows.start as f32) * stride;
                    let rect = egui::Rect::from_min_size(
                        ui.max_rect().left_top() + egui::vec2(0.0, offset),
                        egui::vec2(1.0, row_height),
                    );
                    ui.scroll_to_rect(rect, None);
                }
                for &index in &order[rows] {
                    let document = &self.documents[index];
                    ui.push_id(document.id, |ui| {
                        let title = if document.sheet.modified {
                            format!("{} *", document.name())
                        } else {
                            document.name().to_owned()
                        };
                        let response = ui.add_sized(
                            [ui.available_width(), row_height],
                            Button::selectable(active == index, title).truncate(),
                        );
                        if response.clicked() || response.secondary_clicked() {
                            selection = Some(index);
                            focus(&context);
                        }
                        response.context_menu(|ui| {
                            if let Some(action) = file_menu(
                                ui,
                                document,
                                self.documents.len() > 1,
                                &self.preferences.settings,
                            ) {
                                command = Some((index, action));
                            }
                        });
                        if let Some(path) = &document.sheet.path {
                            response.on_hover_text(path.display().to_string());
                        }
                    });
                }
            });
        ui.interact(
            scroll.inner_rect,
            list_id(),
            Sense::focusable_noninteractive(),
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListBox, true, "Open Files"));

        if let Some((index, action)) = command {
            self.activate_document(index);
            self.action(action, &context);
        } else if let Some(index) = selection {
            self.activate_document(index);
            focus(&context);
        }
    }
}

pub(super) fn file_menu(
    ui: &mut Ui,
    document: &Document,
    has_other_tabs: bool,
    settings: &crate::workspace::Settings,
) -> Option<Action> {
    let path = document.sheet.path.as_deref();
    let existing = is_existing_file(path);
    let mut selected = None;
    for (label, action, enabled) in [
        ("Save", Action::Save, true),
        ("Save As…", Action::SaveAs, true),
        ("Reload", Action::Reload, existing),
        ("Close", Action::Close, true),
        ("Close Others", Action::CloseOthers, has_other_tabs),
        ("Close All", Action::CloseAll, true),
        ("Move / Rename…", Action::Move, existing),
    ] {
        if ui.add_enabled(enabled, Button::new(label)).clicked() {
            selected = Some(action);
            ui.close();
        }
    }
    ui.separator();
    if ui
        .add_enabled(path.is_some(), Button::new("Copy File Location"))
        .clicked()
        && let Some(path) = path
    {
        ui.ctx().copy_text(path.display().to_string());
        ui.close();
    }
    if ui.button("Copy File Name").clicked() {
        ui.ctx().copy_text(document.name().to_owned());
        ui.close();
    }
    let source_control = path
        .and_then(|path| super::source_control::menu(ui, path, settings))
        .map(|request| Action::SourceControl(request.repo, request.operation));
    selected
        .or(source_control)
        .or_else(|| line_ending_menu(ui, document.sheet.line_ending))
}

pub(super) fn line_ending_menu(ui: &mut Ui, current: LineEnding) -> Option<Action> {
    let mut selected = None;
    ui.menu_button("File Format", |ui| {
        for ending in [
            LineEnding::Windows,
            LineEnding::Unix,
            LineEnding::LegacySqlTools,
            LineEnding::ClassicMac,
            LineEnding::Preserve,
        ] {
            if ui
                .selectable_label(current == ending, ending.label())
                .clicked()
            {
                selected = Some(Action::SetLineEnding(ending));
                ui.close();
            }
        }
    });
    selected
}

fn is_existing_file(path: Option<&Path>) -> bool {
    path.and_then(|path| fs::metadata(path).ok())
        .is_some_and(|metadata| metadata.is_file())
}

fn read_navigation(context: &Context) -> Option<Key> {
    if !context.memory(|memory| memory.has_focus(list_id())) {
        return None;
    }
    let key = context.input_mut(|input| {
        [Key::ArrowUp, Key::ArrowDown, Key::Home, Key::End]
            .into_iter()
            .find(|&key| consume_exact_key(input, Modifiers::NONE, key))
    });
    if key.is_some() {
        context.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    }
    key
}

fn navigation_row(key: Key, current: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    match key {
        Key::ArrowUp => Some(current.saturating_sub(1)),
        Key::ArrowDown => Some((current + 1).min(last)),
        Key::Home => Some(0),
        Key::End => Some(last),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Worksheet;

    #[test]
    fn external_deletion_disables_disk_commands_without_discarding_the_draft() -> std::io::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("worksheet.sql");
        fs::write(&path, "SELECT 1 FROM dual;")?;
        let mut sheet = Worksheet::open(path.clone())?;
        sheet.text.push_str("\n-- unsaved edits");
        sheet.modified = true;
        assert!(is_existing_file(sheet.path.as_deref()));

        fs::remove_file(&path)?;
        assert!(!is_existing_file(sheet.path.as_deref()));
        assert_eq!(sheet.path.as_deref(), Some(path.as_path()));
        assert!(sheet.modified);
        assert!(sheet.text.ends_with("-- unsaved edits"));
        assert!(!is_existing_file(Some(directory.path())));
        assert!(!is_existing_file(None));
        Ok(())
    }

    #[test]
    fn keyboard_selection_stays_within_the_sorted_list() {
        assert_eq!(navigation_row(Key::ArrowUp, 0, 3), Some(0));
        assert_eq!(navigation_row(Key::ArrowUp, 2, 3), Some(1));
        assert_eq!(navigation_row(Key::ArrowDown, 2, 3), Some(2));
        assert_eq!(navigation_row(Key::Home, 2, 3), Some(0));
        assert_eq!(navigation_row(Key::End, 0, 3), Some(2));
        assert_eq!(navigation_row(Key::End, 0, 0), None);
    }

    #[test]
    fn alt_nine_opens_the_list_and_arrows_activate_worksheets_by_name() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.new_document("second tab".into(), Some("Alpha".into()));
        app.new_document("third tab".into(), Some("Zulu".into()));
        let mut press = |key, modifiers| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1150.0, 760.0),
                )),
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            };
            context
                .run_ui(raw, |ui| app.desktop(ui))
                .textures_delta
                .clear();
            (app.browser.tab, app.document().name().to_owned())
        };
        let (tab, title) = press(Key::Num9, Modifiers::ALT);
        assert!(tab == super::super::SideTab::OpenFiles);
        assert_eq!(title, "Zulu");
        assert_eq!(press(Key::ArrowUp, Modifiers::NONE).1, "Untitled");
        assert_eq!(press(Key::Home, Modifiers::NONE).1, "Alpha");
        assert_eq!(press(Key::End, Modifiers::NONE).1, "Zulu");
    }
}
