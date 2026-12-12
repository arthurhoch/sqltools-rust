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

    pub(super) fn set_expansion(&mut self, document: &Document, expansion: Expansion) {
        self.update(document.id, &document.sheet.text)
            .set_expansion(expansion);
    }

    pub(super) fn show(&mut self, ui: &mut Ui, document: &mut Document) {
        let outline = self.update(document.id, &document.sheet.text);
        outline.follow_caret(document.editor.caret);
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
            Action::Highlight(index) => outline.highlighted = Some(index),
            Action::FocusRow(index) => {
                outline.highlighted = Some(index);
                outline.keyboard_target = Some(index);
                outline.scroll_to_highlight = true;
                ui.ctx().request_repaint();
            }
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
    Highlight(usize),
    FocusRow(usize),
}

#[derive(Clone, Copy)]
pub(super) enum Expansion {
    TopLevel,
    All,
    Collapsed,
}

struct Branch {
    id: Id,
    parent: Option<usize>,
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
    previous_caret: Option<usize>,
    highlighted: Option<usize>,
    scroll_to_highlight: bool,
    scroll_offset: f32,
    keyboard_target: Option<usize>,
}

impl WorksheetOutline {
    fn update(&mut self, source: &str) {
        if self.source.as_ref() == source {
            return;
        }
        self.source = Arc::from(source);
        self.previous_caret = None;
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
                self.highlighted = None;
                self.keyboard_target = None;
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
            let parent = parents.last().copied();
            let parent_id = parent.map_or_else(
                || Id::unique("worksheet-outline-root"),
                |parent| self.branches[parent].id,
            );
            // Distinguish overloads with the same name within each declaration.
            let ordinal = occurrences
                .entry((parent_id, item.label.as_str()))
                .or_insert(0_usize);
            let id = parent_id.with((&item.label, *ordinal));
            *ordinal += 1;
            self.branches.push(Branch {
                id,
                parent,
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
        map_unchanged_offset(&self.snapshot, &self.source, offset)
    }

    fn follow_caret(&mut self, character: usize) {
        if self.previous_caret.replace(character) == Some(character) || self.items.is_empty() {
            return;
        }
        let offset = script::char_to_byte(&self.source, character);
        let offset = if self.stale() {
            let Some(previous) = map_unchanged_offset(&self.source, &self.snapshot, offset) else {
                return;
            };
            previous
        } else {
            offset
        };
        let mut candidate = self
            .items
            .partition_point(|item| item.bytes.start <= offset)
            .checked_sub(1);
        while let Some(index) = candidate {
            if offset <= self.items[index].bytes.end {
                if self.highlighted != Some(index) {
                    self.highlighted = Some(index);
                    let mut parent = self.branches[index].parent;
                    let mut expanded = false;
                    while let Some(index) = parent {
                        expanded |= !self.branches[index].expanded;
                        self.branches[index].expanded = true;
                        parent = self.branches[index].parent;
                    }
                    if expanded {
                        self.update_visible();
                    }
                    self.scroll_to_highlight = true;
                }
                return;
            }
            candidate = self.branches[index].parent;
        }
    }

    fn show(&mut self, ui: &mut Ui, document: u64) -> Option<Action> {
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
        let button_height =
            ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
        let row_height = ui.spacing().interact_size.y.max(button_height.ceil());
        let row_stride = row_height + ui.spacing().item_spacing.y;
        let mut scroll = egui::ScrollArea::vertical();
        if std::mem::take(&mut self.scroll_to_highlight)
            && let Some(index) = self.highlighted
            && let Ok(row) = self.visible.binary_search(&index)
        {
            let top = row as f32 * row_stride;
            let bottom = top + row_height;
            let height = ui.available_height().max(row_height);
            if top < self.scroll_offset || bottom > self.scroll_offset + height {
                let content_height =
                    self.visible.len() as f32 * row_stride - ui.spacing().item_spacing.y;
                let centered = top - (height - row_height) / 2.0;
                scroll = scroll.vertical_scroll_offset(
                    centered.clamp(0.0, (content_height - height).max(0.0)),
                );
            }
        }
        let mut target_drawn = false;
        ui.push_id(document, |ui| {
            let output = scroll.show_rows(ui, row_height, self.visible.len(), |ui, rows| {
                for &index in &self.visible[rows] {
                    target_drawn |= self.keyboard_target == Some(index);
                    if let Some(row_action) = self.show_row(ui, index, row_height) {
                        action = Some(row_action);
                    }
                }
            });
            self.scroll_offset = output.state.clamped_offset().y;
        });
        if target_drawn {
            self.keyboard_target = None;
        }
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
                    let toggle = ui
                        .add(egui::Button::new(mark).min_size(egui::vec2(16.0, row_height)))
                        .on_hover_text(description);
                    toggle.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            true,
                            format!("{description} {}", item.label),
                        )
                    });
                    toggle.clicked()
                } else {
                    ui.add_space(16.0);
                    false
                };
                let response = ui.add(
                    egui::Button::selectable(
                        self.highlighted == Some(index),
                        format!("{:>4}  {}", item.line, item.label),
                    )
                    .min_size(egui::vec2(0.0, row_height))
                    .truncate(),
                );
                let pointer_click = response.clicked_by(egui::PointerButton::Primary);
                if pointer_click || self.keyboard_target == Some(index) {
                    response.request_focus();
                }
                let keyboard_action = response
                    .has_focus()
                    .then(|| self.row_keys(ui, response.id, index))
                    .flatten();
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
                } else if let Some(keyboard_action) = keyboard_action {
                    Some(keyboard_action)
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
                } else if pointer_click {
                    Some(Action::Highlight(index))
                } else {
                    action
                }
            })
            .inner
        })
        .inner
    }

    fn row_keys(&self, ui: &Ui, id: Id, index: usize) -> Option<Action> {
        use egui::{Key, Modifiers};
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
        let key = ui.input_mut(|input| {
            [
                Key::ArrowDown,
                Key::ArrowUp,
                Key::ArrowLeft,
                Key::ArrowRight,
            ]
            .into_iter()
            .find(|&key| crate::ui::editor::consume_exact_key(input, Modifiers::NONE, key))
        })?;
        let branch = &self.branches[index];
        let has_children = branch.end > index + 1;
        let row = self.visible.binary_search(&index).ok()?;
        let target = match key {
            Key::ArrowUp => row
                .checked_sub(1)
                .and_then(|row| self.visible.get(row).copied()),
            Key::ArrowDown => self.visible.get(row + 1).copied(),
            Key::ArrowLeft if has_children && branch.expanded => {
                return Some(Action::ToggleBranch(index));
            }
            Key::ArrowLeft => branch.parent,
            Key::ArrowRight if has_children && !branch.expanded => {
                return Some(Action::ToggleBranch(index));
            }
            Key::ArrowRight if has_children => Some(index + 1),
            _ => None,
        };
        target.map(Action::FocusRow)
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

fn map_unchanged_offset(from: &str, to: &str, offset: usize) -> Option<usize> {
    let prefix = from
        .bytes()
        .zip(to.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    if offset < prefix {
        return Some(offset);
    }
    let suffix = from.as_bytes()[prefix..]
        .iter()
        .rev()
        .zip(to.as_bytes()[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let from_end = from.len() - offset;
    if from_end > suffix {
        return None;
    }
    let offset = to.len() - from_end;
    to.is_char_boundary(offset).then_some(offset)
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
    fn caret_selects_the_innermost_outline_item_and_reveals_its_ancestors() {
        let mut cache = OutlineCache::default();
        let outline = cache.update(1, SCRIPT);
        let helper = SCRIPT.find("null; end helper").unwrap();
        outline.follow_caret(helper);
        assert_eq!(outline.highlighted, Some(2));
        assert_eq!(outline.visible, [0, 1, 2, 3]);
        assert!(outline.scroll_to_highlight);
        outline.toggle(1);
        outline.follow_caret(helper);
        assert_eq!(outline.visible, [0, 1, 3]);

        let outer = SCRIPT.find("null; end run").unwrap();
        outline.follow_caret(outer);
        assert_eq!(outline.highlighted, Some(1));
        outline.follow_caret(SCRIPT.find("dual").unwrap());
        assert_eq!(outline.highlighted, Some(3));

        let prefix = "-- é\nselect broken(\n/\n";
        let revised = format!("{prefix}{SCRIPT}");
        let outline = cache.update(1, &revised);
        assert!(outline.stale());
        outline.follow_caret(prefix.chars().count() + helper);
        assert_eq!(outline.highlighted, Some(2));
        assert_eq!(outline.visible, [0, 1, 2, 3]);
    }

    #[test]
    fn follows_the_caret_past_the_visible_outline_rows() {
        let context = egui::Context::default();
        let mut app = crate::ui::App::initialize(&context, None, Vec::new());
        app.browser.tab = crate::ui::panels::SideTab::Outline;
        let source = format!(
            "{}select 9999 from dual;",
            "select 1 from dual;\n".repeat(200)
        );
        app.document_mut().sheet.text = source;
        let render = |app: &mut crate::ui::App| {
            let mut frame = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100.0, 740.0),
                    )),
                    ..Default::default()
                },
                |ui| app.desktop(ui),
            );
            frame.textures_delta.clear();
            frame
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.pos.x < 240.0 => {
                        Some(text.galley.text().to_owned())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let shows_last = |labels: &[String]| {
            labels
                .iter()
                .any(|label| label.trim_start().starts_with("201  select 9999"))
        };
        assert!(!shows_last(&render(&mut app)));
        let document = app.document_mut();
        let end = document.sheet.text.len();
        document.editor.select_bytes(&document.sheet.text, end..end);
        render(&mut app);
        let outline = &app.browser.outline.worksheets[&app.document().id];
        assert_eq!(outline.highlighted, Some(200));
        assert!(outline.scroll_offset > 0.0, "outline did not scroll");
        let labels = render(&mut app);
        assert!(shows_last(&labels), "{labels:?}");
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
        let helper_focus = context.memory(|memory| memory.focused());
        for key in [egui::Key::ArrowUp, egui::Key::ArrowRight] {
            render(vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            render(Vec::new());
            if key == egui::Key::ArrowUp {
                assert_ne!(context.memory(|memory| memory.focused()), helper_focus);
            } else {
                assert_eq!(context.memory(|memory| memory.focused()), helper_focus);
            }
        }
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
