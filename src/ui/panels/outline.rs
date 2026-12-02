use std::{collections::HashMap, sync::Arc};

use eframe::egui::{self, Id, Ui};

use crate::{script, ui::Document};

#[derive(Default)]
pub(in crate::ui) struct OutlineCache {
    worksheets: HashMap<u64, WorksheetOutline>,
}

impl OutlineCache {
    pub(in crate::ui) fn forget(&mut self, document: u64) {
        self.worksheets.remove(&document);
    }

    pub(in crate::ui) fn retain_only(&mut self, document: Option<u64>) {
        self.worksheets.retain(|&id, _| Some(id) == document);
    }

    fn update(&mut self, document: u64, source: &str) -> &mut WorksheetOutline {
        let outline = self.worksheets.entry(document).or_default();
        outline.update(source);
        outline
    }

    pub(super) fn show(&mut self, ui: &mut Ui, document: &mut Document) {
        let outline = self.update(document.id, &document.sheet.text);
        let Some(action) = outline.show(ui, document.id) else {
            return;
        };
        match action {
            Action::Navigate {
                index,
                focus_editor,
            } => {
                let item = &outline.items[index];
                let text = &document.sheet.text;
                let offset = outline.current_offset(item.bytes.start).unwrap_or_else(|| {
                    text.split_inclusive('\n')
                        .take(item.line.saturating_sub(1))
                        .map(str::len)
                        .sum()
                });
                document
                    .editor
                    .select_bytes_with_focus(text, offset..offset, focus_editor);
                document.editor.goto = Some(document.editor.line_column.0);
            }
            Action::Select {
                index,
                focus_editor,
            } => {
                let item = &outline.items[index];
                document.editor.select_bytes_with_focus(
                    &document.sheet.text,
                    item.bytes.clone(),
                    focus_editor,
                );
                document.editor.goto = Some(item.line);
            }
            Action::ToggleEditorFold(line) => {
                document
                    .editor
                    .toggle_fold(&document.sheet.text, line.saturating_sub(1));
            }
            Action::ToggleBranch(index) => outline.toggle(index),
            Action::SetExpansion(expansion) => outline.set_expansion(expansion),
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Navigate { index: usize, focus_editor: bool },
    Select { index: usize, focus_editor: bool },
    ToggleEditorFold(usize),
    ToggleBranch(usize),
    SetExpansion(Expansion),
}

#[derive(Clone, Copy)]
enum Expansion {
    TopLevel,
    All,
    Collapsed,
}

struct Branch {
    id: Id,
    end: usize,
    expanded: bool,
}

#[derive(Default)]
struct WorksheetOutline {
    source: Arc<str>,
    snapshot: Arc<str>,
    items: Vec<script::OutlineItem>,
    branches: Vec<Branch>,
    visible: Vec<usize>,
    has_children: bool,
}

impl WorksheetOutline {
    fn update(&mut self, source: &str) {
        if self.source.as_ref() == source {
            return;
        }
        self.source = Arc::from(source);
        if self.items.is_empty() || script::outline_is_complete(source) {
            let items = script::outline_items(source);
            let same_structure = self.items.len() == items.len()
                && self
                    .items
                    .iter()
                    .zip(&items)
                    .all(|(old, new)| old.depth == new.depth && old.label == new.label);
            self.items = items;
            self.snapshot = Arc::clone(&self.source);
            if !same_structure {
                self.rebuild_branches();
            }
        }
    }

    fn rebuild_branches(&mut self) {
        self.has_children = self.items.iter().any(|item| item.depth > 0);
        let previous: HashMap<_, _> = self
            .branches
            .drain(..)
            .map(|branch| (branch.id, branch.expanded))
            .collect();
        let mut parents: Vec<usize> = Vec::new();
        let mut occurrences = HashMap::new();
        for (index, item) in self.items.iter().enumerate() {
            while let Some(parent) =
                parents.pop_if(|parent| self.items[*parent].depth >= item.depth)
            {
                self.branches[parent].end = index;
            }
            let parent_id = parents.last().map_or_else(
                || Id::unique("worksheet-outline-root"),
                |&parent| self.branches[parent].id,
            );
            // Distinguish overloads with the same name within each declaration.
            let ordinal = occurrences
                .entry((parent_id, item.label.as_str()))
                .or_insert(0_usize);
            let id = parent_id.with((&item.label, *ordinal));
            *ordinal += 1;
            self.branches.push(Branch {
                id,
                end: self.items.len(),
                expanded: previous.get(&id).copied().unwrap_or(item.depth == 0),
            });
            parents.push(index);
        }
        self.update_visible();
    }

    fn update_visible(&mut self) {
        self.visible.clear();
        let mut index = 0;
        while let Some(branch) = self.branches.get(index) {
            self.visible.push(index);
            index = if branch.expanded {
                index + 1
            } else {
                branch.end
            };
        }
    }

    fn toggle(&mut self, index: usize) {
        self.branches[index].expanded ^= true;
        self.update_visible();
    }

    fn set_expansion(&mut self, expansion: Expansion) {
        for (item, branch) in self.items.iter().zip(&mut self.branches) {
            match expansion {
                Expansion::All => branch.expanded = true,
                Expansion::TopLevel if item.depth == 0 => branch.expanded = true,
                Expansion::Collapsed if item.depth == 0 => branch.expanded = false,
                _ => {}
            }
        }
        self.update_visible();
    }

    fn stale(&self) -> bool {
        !Arc::ptr_eq(&self.source, &self.snapshot)
    }

    fn current_offset(&self, offset: usize) -> Option<usize> {
        if !self.stale() {
            return Some(offset);
        }
        let prefix = self
            .snapshot
            .bytes()
            .zip(self.source.bytes())
            .take_while(|(old, new)| old == new)
            .count();
        if offset < prefix {
            return Some(offset);
        }
        let suffix = self.snapshot.as_bytes()[prefix..]
            .iter()
            .rev()
            .zip(self.source.as_bytes()[prefix..].iter().rev())
            .take_while(|(old, new)| old == new)
            .count();
        let from_end = self.snapshot.len() - offset;
        if from_end > suffix {
            return None;
        }
        let offset = self.source.len() - from_end;
        self.source.is_char_boundary(offset).then_some(offset)
    }

    fn show(&self, ui: &mut Ui, document: u64) -> Option<Action> {
        if self.items.is_empty() {
            ui.label("No statements or declarations in this outline.");
            return None;
        }
        if self.stale() {
            ui.label("Incomplete worksheet. Showing the previous outline.");
        }
        let mut action = None;
        if self.has_children {
            ui.menu_button("Expand", |ui| {
                action = expansion_menu(ui).map(Action::SetExpansion);
            });
        }
        let row_height = ui.spacing().interact_size.y;
        ui.push_id(document, |ui| {
            egui::ScrollArea::vertical().show_rows(
                ui,
                row_height,
                self.visible.len(),
                |ui, rows| {
                    for &index in &self.visible[rows] {
                        if let Some(row_action) = self.show_row(ui, index, row_height) {
                            action = Some(row_action);
                        }
                    }
                },
            );
        });
        action
    }

    fn show_row(&self, ui: &mut Ui, index: usize, row_height: f32) -> Option<Action> {
        let branch = &self.branches[index];
        let item = &self.items[index];
        ui.push_id(branch.id, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(item.depth as f32 * 13.0);
                let toggle = if branch.end > index + 1 {
                    let (mark, description) = if branch.expanded {
                        ("−", "Collapse declaration")
                    } else {
                        ("+", "Expand declaration")
                    };
                    ui.add(egui::Button::new(mark).min_size(egui::vec2(16.0, row_height)))
                        .on_hover_text(description)
                        .clicked()
                } else {
                    ui.add_space(16.0);
                    false
                };
                let response = ui.add(
                    egui::Button::selectable(false, format!("{:>4}  {}", item.line, item.label))
                        .truncate(),
                );
                let pointer_click = response.clicked_by(egui::PointerButton::Primary);
                if pointer_click {
                    response.request_focus();
                }
                let mut action = None;
                response.context_menu(|ui| action = self.row_menu(ui, index));
                let navigate = response.double_clicked() || (!pointer_click && response.clicked());
                response.on_hover_ui(|ui| {
                    ui.set_max_width(420.0);
                    let source = self.snapshot[item.bytes.clone()].trim_end();
                    let mut excerpt: String = source.chars().take(600).collect();
                    if excerpt.len() < source.len() {
                        excerpt.push('…');
                    }
                    ui.monospace(excerpt);
                });
                if toggle {
                    Some(Action::ToggleBranch(index))
                } else if navigate && ui.input(|input| input.modifiers.shift) && !self.stale() {
                    Some(Action::Select {
                        index,
                        focus_editor: pointer_click,
                    })
                } else if navigate {
                    Some(Action::Navigate {
                        index,
                        focus_editor: pointer_click,
                    })
                } else {
                    action
                }
            })
            .inner
        })
        .inner
    }

    fn row_menu(&self, ui: &mut Ui, index: usize) -> Option<Action> {
        let item = &self.items[index];
        if ui.button("Go to Definition").clicked() {
            ui.close();
            return Some(Action::Navigate {
                index,
                focus_editor: true,
            });
        }
        if ui
            .add_enabled(!self.stale(), egui::Button::new("Select in Editor"))
            .clicked()
        {
            ui.close();
            return Some(Action::Select {
                index,
                focus_editor: true,
            });
        }
        if ui.button("Copy Name").clicked() {
            ui.ctx().copy_text(item.label.clone());
            ui.close();
        }
        if ui
            .add_enabled(!self.stale(), egui::Button::new("Toggle Fold in Editor"))
            .clicked()
        {
            ui.close();
            return Some(Action::ToggleEditorFold(item.line));
        }
        if self.has_children {
            ui.separator();
            return expansion_menu(ui).map(Action::SetExpansion);
        }
        None
    }
}

fn expansion_menu(ui: &mut Ui) -> Option<Expansion> {
    let mut selected = None;
    for (label, expansion) in [
        ("Expand Top Level", Expansion::TopLevel),
        ("Expand All", Expansion::All),
        ("Collapse All", Expansion::Collapsed),
    ] {
        if ui.button(label).clicked() {
            selected = Some(expansion);
            ui.close();
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = concat!(
        "create package body tools as\n",
        "  procedure run is\n",
        "    procedure helper is begin null; end helper;\n",
        "  begin null; end run;\n",
        "end tools;\n/\n",
        "select 1 from dual;",
    );

    #[test]
    fn worksheet_outlines_replace_positions_and_clear_without_affecting_other_tabs() {
        let mut cache = OutlineCache::default();
        assert_eq!(
            cache.update(1, "select 1 from dual;").items[0].bytes.start,
            0
        );

        let prefix = "-- ñ\n";
        let edited = format!("{prefix}select 1 from dual;");
        assert_eq!(cache.update(1, &edited).items[0].bytes.start, prefix.len());
        assert_eq!(
            cache.update(2, "delete from demo;").items[0].label,
            "delete from demo"
        );
        let cleared = cache.update(2, "");
        assert!(cleared.items.is_empty());
        assert!(cleared.visible.is_empty());
        assert_eq!(cache.update(1, &edited).items[0].bytes.start, prefix.len());
    }

    #[test]
    fn retains_complete_snapshot_and_maps_unchanged_offsets_across_tab_switches() {
        let mut cache = OutlineCache::default();
        let original = "create package tools as procedure run; end tools;\n/";
        let outline = cache.update(1, original);
        assert_eq!(outline.items.len(), 2);
        let member = outline.items[1].bytes.start;

        let unfinished = "create package tools as procedure incomplete(";
        let outline = cache.update(1, unfinished);
        assert!(outline.stale());
        assert_eq!(&*outline.snapshot, original);
        assert_eq!(outline.current_offset(0), Some(0));
        assert_eq!(outline.current_offset(member), Some(member));

        let first_parse = cache.update(2, "select unfinished(");
        assert!(!first_parse.stale());
        assert!(first_parse.items[0].label.starts_with("select"));
        assert!(cache.update(1, unfinished).stale());

        let prefix = "-- café\nselect broken(\n/\n";
        let outline = cache.update(1, &format!("{prefix}{original}"));
        assert!(outline.stale());
        assert_eq!(outline.current_offset(member), Some(prefix.len() + member));

        let finished = cache.update(
            1,
            "create package tools as procedure finished; end tools;\n/",
        );
        assert!(!finished.stale());
        assert_eq!(finished.items[1].label, "PROCEDURE finished");
    }

    #[test]
    fn expansion_commands_skip_collapsed_descendants_and_restore_nested_state() {
        let mut cache = OutlineCache::default();
        let outline = cache.update(1, SCRIPT);
        assert_eq!(outline.visible, [0, 1, 3]);
        assert_eq!(outline.items[1].label, "PROCEDURE run");
        assert_eq!(outline.items[2].label, "PROCEDURE helper");
        assert!(SCRIPT[outline.items[1].bytes.clone()].ends_with("end run;"));
        assert!(SCRIPT[outline.items[2].bytes.clone()].ends_with("end helper;"));

        outline.set_expansion(Expansion::All);
        assert_eq!(outline.visible, [0, 1, 2, 3]);
        outline.set_expansion(Expansion::Collapsed);
        assert_eq!(outline.visible, [0, 3]);
        outline.set_expansion(Expansion::TopLevel);
        assert_eq!(outline.visible, [0, 1, 2, 3]);
        outline.toggle(1);
        assert_eq!(outline.visible, [0, 1, 3]);
        outline.toggle(0);
        assert_eq!(outline.visible, [0, 3]);

        let amended = format!("select 2 from dual;\n{SCRIPT}");
        assert_eq!(cache.update(2, SCRIPT).visible, [0, 1, 3]);
        assert_eq!(cache.update(1, &amended).visible, [0, 1, 4]);
        cache.retain_only(Some(1));
        assert_eq!(cache.worksheets.len(), 1);
        cache.forget(1);
        assert_eq!(cache.update(1, SCRIPT).visible, [0, 1, 3]);
    }

    #[test]
    fn expand_button_reveals_nested_routine_and_shift_enter_selects_its_body() {
        let context = egui::Context::default();
        let mut app = crate::ui::App::initialize(&context, None, Vec::new());
        app.document_mut().sheet.text = SCRIPT.into();
        app.browser.tab = crate::ui::panels::SideTab::Outline;

        let mut render = |events| {
            let mut frame = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100.0, 740.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.desktop(ui),
            );
            frame.textures_delta.clear();
            frame
                .shapes
                .into_iter()
                .filter_map(|shape| {
                    let egui::Shape::Text(text) = shape.shape else {
                        return None;
                    };
                    let position = text.pos + text.galley.rect.center().to_vec2();
                    Some((text.galley.text().to_owned(), position))
                })
                .collect::<Vec<_>>()
        };
        let initial = render(Vec::new());
        assert!(
            !initial
                .iter()
                .any(|(label, _)| label.contains("PROCEDURE helper"))
        );
        let (_, expand) = initial.iter().find(|(label, _)| label == "+").unwrap();
        let click = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        render(vec![
            egui::Event::PointerMoved(*expand),
            click(*expand, true),
        ]);
        render(vec![click(*expand, false)]);
        let expanded = render(Vec::new());
        let (_, helper) = expanded
            .iter()
            .find(|(label, _)| label.ends_with("PROCEDURE helper"))
            .unwrap();
        render(vec![
            egui::Event::PointerMoved(*helper),
            click(*helper, true),
        ]);
        render(vec![click(*helper, false)]);
        render(vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
        ]);
        assert_eq!(
            &SCRIPT[app.document().editor.selection.clone()],
            "procedure helper is begin null; end helper;"
        );
        assert_eq!(app.document().sheet.text, SCRIPT);
        assert!(!app.document().editor_focused(&context));
    }
}
