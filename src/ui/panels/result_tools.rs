#[cfg(test)]
mod tests;

use super::query_grid::RecordMove;
use super::{App, GridFormat, GridView, ResultGrid, ResultTab, Results, Transfer, Ui, egui, vec2};

#[derive(Clone, Copy)]
enum Command {
    Rotate,
    SizeData,
    SizeHeaders,
    Move(RecordMove),
}

// The indices refer to the same BookletToolbar strip as the Rust result tabs.
const TOOLS: [(usize, &str, Command); 9] = [
    (6, "Rotate grid", Command::Rotate),
    (7, "Size Columns to Data", Command::SizeData),
    (8, "Size Columns to Headers", Command::SizeHeaders),
    (9, "The Home", Command::Move(RecordMove::Home)),
    (10, "Page Up", Command::Move(RecordMove::PageUp)),
    (11, "Previous", Command::Move(RecordMove::Previous)),
    (12, "Next", Command::Move(RecordMove::Next)),
    (13, "Page Down", Command::Move(RecordMove::PageDown)),
    (14, "The End", Command::Move(RecordMove::End)),
];

impl Results {
    fn selected_tool(&self, command: Command) -> bool {
        match command {
            Command::Rotate => self.pivot,
            Command::SizeData => self.query_grid.fit_data() == Some(true),
            Command::SizeHeaders => self.query_grid.fit_data() == Some(false),
            Command::Move(_) => false,
        }
    }

    pub(in crate::ui) fn auto_tab(&mut self, tab: ResultTab) {
        if !self.pinned {
            self.tab = tab;
        }
    }

    fn can_run(&self, command: Command) -> bool {
        let Some(result) = self.grids.get(self.active) else {
            return false;
        };
        let count = result.grid.rows.len();
        let current = self.query_grid.current_record(self.pivot);
        if result.grid.columns.is_empty() {
            return false;
        }
        match command {
            Command::Rotate => count > 0,
            Command::SizeData | Command::SizeHeaders => !self.pivot || count > 0,
            Command::Move(RecordMove::Home | RecordMove::PageUp | RecordMove::Previous) => {
                current > 0
            }
            Command::Move(_) => current + 1 < count,
        }
    }

    fn run(&mut self, ui: &Ui, command: Command) {
        let grid = &self.grids[self.active].grid;
        self.tab = ResultTab::Query;
        match command {
            Command::Rotate => {
                self.pivot = !self.pivot;
                self.query_grid.rotate();
            }
            Command::SizeData | Command::SizeHeaders => {
                self.query_grid.fit_columns(
                    ui,
                    GridView::new(grid, self.pivot),
                    matches!(command, Command::SizeData),
                );
            }
            Command::Move(action) => {
                self.query_grid
                    .move_record(action, self.pivot, grid.rows.len())
            }
        }
    }

    pub(super) fn size_menu(&mut self, ui: &mut Ui) -> bool {
        self.command_group(ui, &TOOLS[1..3])
    }

    pub(super) fn navigation_menu(&mut self, ui: &mut Ui) -> bool {
        let rotate = self.command_group(ui, &TOOLS[..1]);
        let mut moved = false;
        ui.menu_button("Navigate", |ui| moved = self.command_group(ui, &TOOLS[3..]));
        rotate || moved
    }

    fn command_group(&mut self, ui: &mut Ui, tools: &[(usize, &str, Command)]) -> bool {
        for &(_, label, command) in tools {
            let label = if matches!(command, Command::Rotate) {
                "Rotate grid (Pivot)"
            } else {
                label
            };
            let button = egui::Button::new(label).selected(self.selected_tool(command));
            if ui.add_enabled(self.can_run(command), button).clicked() {
                self.run(ui, command);
                ui.close();
                return true;
            }
        }
        false
    }

    fn clear_current(&mut self) {
        self.grids.remove(self.active);
        self.active = self.active.min(self.grids.len().saturating_sub(1));
        self.query_grid.reset_view();
        self.pending_output = None;
    }
}

impl ResultGrid {
    fn timing(&self) -> Option<String> {
        let first = self.first_rows?;
        let first_s = first.as_secs_f64();
        Some(match (self.page_ready, self.filling) {
            (Some(page), _) if page == first => format!("{first_s:.3} s"),
            (Some(page), _) => format!(
                "First batch {first_s:.3} s · Page {:.3} s",
                page.as_secs_f64()
            ),
            (None, Some(_)) => format!("First batch {first_s:.3} s · Loading page…"),
            (None, None) => format!("First batch {first_s:.3} s · Page incomplete"),
        })
    }

    pub(super) fn show_status(&self, ui: &mut Ui, current: usize) {
        let count = self.grid.rows.len();
        if count == 0 {
            ui.label("No records");
        } else {
            let more = if self.grid.more.is_some() { "+" } else { "" };
            ui.add(egui::Label::new(format!("Record {} of {count}{more}", current + 1)).extend())
                .on_hover_text("Position among fetched records. + means more rows are available.");
        }
        if let Some(timing) = self.timing() {
            ui.add(egui::Label::new(timing).extend())
                .on_hover_text("Elapsed from Run until the worksheet received the rows.");
        }
    }
}

impl App {
    pub(super) fn save_plan_view(&mut self, text: bool) {
        if self.preferences.settings.plan_text != text {
            self.preferences.settings.plan_text = text;
            self.persist_preferences();
        }
    }

    pub(super) fn plan_view_menu(&mut self, ui: &mut Ui) {
        ui.menu_button("▼", |ui| {
            for (label, text) in [("Plain Text", true), ("Tree", false)] {
                if ui
                    .selectable_label(self.preferences.settings.plan_text == text, label)
                    .clicked()
                {
                    self.save_plan_view(text);
                    self.document_mut().results.tab = ResultTab::Plan;
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("Explain Plan view");
    }

    pub(super) fn result_pin(&mut self, ui: &mut Ui) {
        let pinned = self.document().results.pinned;
        let (icon, label) = if pinned {
            (18, "Enable auto switching panes")
        } else {
            (17, "Disable auto switching panes")
        };
        if self.icons.result_tool(ui, icon, label, true, pinned) {
            self.document_mut().results.pinned = !pinned;
        }
    }

    pub(super) fn grid_toolbar(&mut self, ui: &mut Ui) {
        let mut export = None;
        let results = &mut self.documents[self.active].results;
        let query = results.tab == ResultTab::Query;
        ui.scope(|ui| {
            ui.spacing_mut().button_padding = vec2(2.0, 1.0);
            ui.spacing_mut().item_spacing.x = 1.0;
            for (index, label, command) in TOOLS {
                if index == 9 {
                    ui.separator();
                }
                let selected = results.selected_tool(command);
                if self.icons.result_tool(
                    ui,
                    index,
                    label,
                    query && results.can_run(command),
                    selected,
                ) {
                    results.run(ui, command);
                }
            }
            ui.separator();
            let ready = query
                && self.job.is_none()
                && self.grid_transfer.is_none()
                && results.grids.get(results.active).is_some_and(|g| {
                    g.filling.is_none() && !g.grid.rows.is_empty() && !g.grid.columns.is_empty()
                });
            if self
                .icons
                .result_tool(ui, 21, "Clear rows from current grid", ready, false)
            {
                results.clear_current();
            }
            ui.separator();
            for (icon, hint, format) in [
                (19, "Open with default HTML viewer…", GridFormat::Html),
                (20, "Open with default CSV viewer…", GridFormat::Csv),
            ] {
                if self.icons.result_tool(ui, icon, hint, ready, false)
                    && let Some(result) = results.grids.get(results.active)
                {
                    export = Some(results.query_grid.request(
                        GridView::new(&result.grid, results.pivot),
                        Transfer::Preview,
                        format,
                        self.preferences.settings.grid_output_headers,
                        false,
                        false,
                    ));
                }
            }
            ui.separator();
            if self
                .icons
                .result_tool(ui, 16, "Grid Settings…", true, false)
            {
                self.grid_settings_open = true;
            }
        });
        if let Some(request) = export {
            self.perform_grid_output(ui.ctx(), request);
        }
    }
}
