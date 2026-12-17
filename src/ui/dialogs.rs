mod cell_preview;
mod connection;

pub(super) use connection::ConnectDialog;

use std::{path::PathBuf, sync::mpsc, thread};

use eframe::egui::{self, Context, Key, RichText, Ui};
use regex::{Regex, RegexBuilder};

use crate::{oracle::Task, workspace};

use super::{Action, App, Confirm, DEVELOPER_TOOLS_URL, ResultTab, apply_style, editor};

pub(super) fn dialog_window(
    context: &Context,
    id: egui::Id,
    title: &str,
    width: f32,
    height: f32,
    contents: impl FnOnce(&mut Ui),
) -> bool {
    let mut close = false;
    let screen = context.content_rect();
    let modal = egui::Modal::new(id)
        .backdrop_color(egui::Color32::from_black_alpha(24))
        .show(context, |ui| {
            ui.set_width(width.min((screen.width() - 40.0).max(160.0)));
            ui.add(egui::Label::new(RichText::new(title).heading()).truncate())
                .on_hover_text(title);
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(height.min((screen.height() - 110.0).max(100.0)))
                .show(ui, |ui| {
                    contents(ui);
                    reveal_focus(ui);
                });
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.button("Close").clicked();
            });
        });
    !close && !modal.should_close()
}

pub(super) fn reveal_focus(ui: &Ui) {
    let Some(focused) = ui.memory(|memory| memory.focused()) else {
        return;
    };
    if let Some(response) = ui.ctx().read_response(focused)
        && response.layer_id == ui.layer_id()
        && response.gained_focus()
        && ui.min_rect().intersects(response.rect)
        && !ui.clip_rect().contains_rect(response.rect)
    {
        ui.scroll_to_rect(response.rect, None);
    }
}

#[derive(Default)]
pub(super) struct FindDialog {
    pub open: bool,
    pub files_open: bool,
    needle: String,
    replace: String,
    file_needle: String,
    folder: String,
    case_sensitive: bool,
    regex: bool,
    error: String,
}

impl App {
    pub(super) fn cancel_script_connection(&mut self) {
        if self.script_connect_line.take().is_some() {
            self.connect.clear();
            if let Some(worker) = &self.worker {
                worker.cancel();
            }
        }
    }

    pub(super) fn dialogs(&mut self, context: &Context) {
        self.launcher.take_if(|launcher| launcher.show(context));
        self.connection_dialog(context);
        if self.confirm.is_none() {
            self.substitution_dialog(context);
        }
        self.confirm_dialog(context);
        self.settings_dialog(context);
        self.grid_settings_dialog(context);
        self.file_settings_dialog(context);
        self.format_settings_dialog(context);
        self.extraction_settings(context);
        self.show_print_dialog(context);
        self.show_diff_dialog(context);
        self.show_statistics_settings(context);
        self.show_administration_review(context);
        self.show_split_lines(context);
        self.find_dialog(context);
        self.find_files_dialog(context);
        self.goto_dialog(context);
        self.help_dialog(context);
        if let Some((title, value)) = &self.cell_view
            && !cell_preview::show(context, title, value)
        {
            self.cell_view = None;
        }
        if self.about_open {
            self.about_open = dialog_window(
                context,
                egui::Id::unique("about-sqltools"),
                "About SQLTools",
                340.0,
                200.0,
                |ui| {
                    ui.heading("SQLTools Rust");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label("Native Oracle worksheet and object browser.");
                    ui.separator();
                    ui.label("Based on SQLTools by Aleksey Kochetov and contributors.");
                    ui.label("Oracle thin driver shared with DB MCP.");
                    ui.label("GNU General Public License v3");
                    ui.separator();
                    ui.hyperlink_to("Buy Me a Coffee", "https://buymeacoffee.com/arthurhoch");
                    ui.hyperlink_to("Explore more developer tools", DEVELOPER_TOOLS_URL);
                },
            );
        }
    }

    fn format_settings_dialog(&mut self, context: &Context) {
        let Some(options) = &mut self.format_options else {
            return;
        };
        let mut apply = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("sql-format-settings")).show(context, |ui| {
            ui.heading("SQL and PL/SQL Format Settings");
            egui::ScrollArea::vertical()
                .max_height((context.content_rect().height() - 130.0).max(120.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::Slider::new(&mut options.indent_width, 1..=8).text("Indent width"),
                    );
                    ui.add(egui::Slider::new(&mut options.line_width, 40..=240).text("Line width"));
                    ui.add(
                        egui::Slider::new(&mut options.items_per_row, 1..=16)
                            .text("List items per line"),
                    );
                    ui.checkbox(
                        &mut options.linked_merge_lists,
                        "Align MERGE INSERT column and value lists",
                    );
                    ui.checkbox(&mut options.brick_lists, "Pack SELECT and INSERT lists");
                    ui.checkbox(
                        &mut options.compact_selects,
                        "Keep short SELECT statements on one line",
                    );
                    ui.checkbox(
                        &mut options.keep_first_projection_inline,
                        "Keep the first SELECT item on the first line",
                    );
                    ui.checkbox(
                        &mut options.lowercase_aliases,
                        "Lowercase explicit unquoted aliases",
                    );
                    ui.collapsing("PL/SQL blank lines", |ui| {
                        let plsql = &mut options.plsql;
                        for (setting, label) in [
                            (&mut plsql.separate_declarations, "After cursors and types"),
                            (&mut plsql.separate_subprograms, "Around subprograms"),
                            (&mut plsql.separate_control_flow, "Around control flow"),
                            (&mut plsql.separate_dml, "Around SQL statements"),
                            (
                                &mut plsql.blank_before_comments,
                                "Before standalone comments",
                            ),
                            (
                                &mut plsql.blank_after_unit_header,
                                "Inside package and type boundaries",
                            ),
                        ] {
                            ui.checkbox(setting, label);
                        }
                    });
                    reveal_focus(ui);
                });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Format").clicked() {
                    apply = Some(true);
                }
                if ui.button("Save Settings").clicked() {
                    apply = Some(false);
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if let Some(format) = apply {
            self.preferences.settings.formatting = *options;
            self.format_options = None;
            self.persist_preferences();
            if format {
                self.editor_action(Action::Format, context);
            }
        } else if cancel || modal.should_close() {
            self.format_options = None;
        }
    }

    fn extraction_settings(&mut self, context: &Context) {
        let Some(options) = self.extraction_options.as_mut() else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let modal =
            egui::Modal::new(egui::Id::unique("schema-extraction-settings")).show(context, |ui| {
                ui.heading("Schema Extraction Settings");
                ui.checkbox(&mut options.comments, "Include comments");
                ui.checkbox(&mut options.grants, "Include grants");
                ui.checkbox(
                    &mut options.order_dependencies,
                    "Order objects by dependency",
                );
                ui.checkbox(
                    &mut options.omit_local_index_partitions,
                    "Omit local index partition definitions",
                );
                ui.separator();
                ui.horizontal(|ui| {
                    save = ui.button("OK").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if save {
            self.preferences.settings.extraction = *options;
            self.extraction_options = None;
            self.persist_preferences();
        } else if cancel || modal.should_close() {
            self.extraction_options = None;
        }
    }

    fn substitution_dialog(&mut self, context: &Context) {
        let Some(prompt) = &mut self.substitution else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let modal =
            egui::Modal::new(egui::Id::unique("oracle-script-substitution")).show(context, |ui| {
                ui.heading("Substitution Variable");
                ui.label(format!(
                    "Enter a value for &{} on line {}.",
                    prompt.variable, prompt.line
                ));
                let response =
                    ui.add(egui::TextEdit::singleline(&mut prompt.value).desired_width(270.0));
                if std::mem::take(&mut prompt.focus) {
                    response.request_focus();
                }
                submit = response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                ui.horizontal(|ui| {
                    submit |= ui.button("OK").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if cancel || modal.should_close() {
            if let Some(worker) = &self.worker {
                worker.cancel();
            }
            self.substitution = None;
        } else if submit {
            let value = std::mem::take(&mut prompt.value);
            if self
                .worker
                .as_ref()
                .is_some_and(|worker| worker.provide_substitution(value))
                && let Some(job) = &mut self.job
            {
                job.label = "Executing";
            }
            self.substitution = None;
        }
    }

    fn help_dialog(&mut self, context: &Context) {
        if !self.help_open {
            return;
        }
        self.help_open = dialog_window(
            context,
            egui::Id::unique("sqltools-help"),
            "SQLTools Help",
            480.0,
            420.0,
            |ui| {
                ui.heading("Worksheet");
                egui::Grid::new("help-worksheet-shortcuts")
                    .striped(true)
                    .show(ui, |ui| {
                        for (shortcut, action) in [
                            ("F10 / Ctrl+Enter", "Execute the current statement"),
                            ("F5", "Execute the worksheet or selection"),
                            ("Ctrl+F5", "Execute from the cursor"),
                            ("Ctrl+F10", "Execute and step"),
                            ("F9", "Explain plan"),
                            ("Esc", "Request cancellation"),
                            ("F4 / Shift+F4", "Next / previous worksheet error"),
                            ("F11 / Ctrl+F11", "Quick query / quick count"),
                            ("F12 / Ctrl+F12", "Find object / load DDL"),
                            ("F3 / Shift+F3", "Find next / previous"),
                            ("Alt+3 / Alt+4", "Object List / Code Outline"),
                            ("Ctrl+Shift+Space", "Complete identifiers"),
                            (
                                "Ctrl+] / Ctrl+Shift+]",
                                "Find matching token / select its range",
                            ),
                            (
                                "Ctrl+Shift+0…9 / Ctrl+0…9",
                                "Set / go to a numbered bookmark",
                            ),
                        ] {
                            ui.monospace(shortcut);
                            ui.label(action);
                            ui.end_row();
                        }
                    });
                ui.separator();
                ui.heading("Writing SQL");
                ui.label("Place the cursor over an object or alias and press F12 to see its source and metadata. Alt-click performs the same command. For column completion after a qualifier, use Ctrl+Shift+Space.");
                ui.label("Use Text and Text/Format to change case, indent, wrap selected lines, or format a SQL statement. F8 selects stream mode. Ctrl+Shift+F8 switches to column mode. View → Code Folding controls statement and block folds.");
                ui.separator();
                ui.heading("Object List");
                ui.label("Choose a schema, object type, and name filter. Double-click an object for its dictionary properties. Right-click for source, DDL, quick queries, and actions for that object.");
                ui.separator();
                ui.heading("SQL*Plus commands");
                ui.label("End an anonymous or stored PL/SQL block with a slash on its own line. Use Bind Variables to enter values for :name.");
                ui.label("REM, PROMPT, DEFINE, UNDEFINE, VAR, PRINT, EXEC, CONNECT, DISCONNECT, SET DEFINE, SET SERVEROUTPUT, SHOW USER");
                ui.separator();
                ui.heading("Workspaces");
                ui.label("Open .oe-workspace and .oe-snapshot files from File → Workspace. Save sessions with the current worksheet text using Workspace or Snapshot.");
            },
        );
    }

    fn import_profiles(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("SQLTools connections", &["json", "xml"])
            .pick_file()
        else {
            return;
        };
        let result = if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"))
        {
            crate::legacy::read_profiles(&path)
        } else {
            connection::transfer::read(&path)
        };
        let incoming = match result {
            Ok(profiles) => profiles,
            Err(error) => {
                self.notice(format!("Could not import connections: {error}"));
                return;
            }
        };
        let count = incoming.len();
        let mut profiles = self.preferences.profiles.clone();
        let imported = connection::transfer::merge(&mut profiles, incoming);
        if imported > 0 {
            let previous = std::mem::replace(&mut self.preferences.profiles, profiles);
            if let Err(error) = self.write_preferences() {
                self.preferences.profiles = previous;
                self.notice(format!("Could not save imported connections: {error}"));
                return;
            }
        }
        self.notice(format!(
            "Connections imported: {imported}. Duplicates skipped: {}.",
            count - imported
        ));
    }

    fn export_profiles(&mut self) {
        let profiles = &self.preferences.profiles;
        if profiles.is_empty() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("SQLTools connections", &["json"])
            .set_file_name("sqltools-connections.json")
            .save_file()
        else {
            return;
        };
        match connection::transfer::write(&path, profiles) {
            Ok(()) => self.notice(format!(
                "Exported {} connections. Passwords stay in the system keychain.",
                profiles.len()
            )),
            Err(error) => self.notice(format!("Could not export connections: {error}")),
        }
    }

    fn confirm_dialog(&mut self, context: &Context) {
        let Some(confirm) = self.confirm else {
            return;
        };
        let (title, message, accept, save) = match confirm {
            Confirm::Close(index) => ("Close worksheet", format!("Save changes to {}?", self.documents[index].name()), "Discard", true),
            Confirm::CloseWorksheets(keep) => (
                if keep.is_some() { "Close other worksheets" } else { "Close all worksheets" },
                "Save changes to the worksheets being closed?".into(),
                "Discard",
                true,
            ),
            Confirm::Exit if self.job.is_some() => ("Exit SQLTools", "An Oracle call is still running. Its outcome may be unknown.".into(), "Exit", false),
            Confirm::Exit if self.session.pending_transaction => ("Exit SQLTools", "The open Oracle transaction will be rolled back on disconnect.".into(), "Exit", false),
            Confirm::Exit => ("Exit SQLTools", "Save modified worksheets before exiting?".into(), "Exit", true),
            Confirm::Disconnect => ("Disconnect", "Disconnect and roll back the open transaction?".into(), "Disconnect", false),
            Confirm::AbandonConnection => (
                "Abandon Oracle connection",
                "The worksheet will disconnect immediately. Oracle may finish a call already sent. SQLTools will attempt to roll back any open transaction when the call returns.".into(),
                "Abandon Connection",
                false,
            ),
            Confirm::RecoverConnection if self.job.is_none() && self.session.pending_transaction => (
                "Reconnect to Oracle",
                "This session has an open transaction. Commit first to keep your changes, or open a new session to roll them back.".into(),
                "Open New Session",
                false,
            ),
            Confirm::RecoverConnection => (
                "Reconnect to Oracle",
                "Open a new session now? SQLTools will abandon the previous session and attempt to roll back open work. A call already sent may have completed. Check its outcome in Oracle before running it again.".into(),
                "Open New Session",
                false,
            ),
            Confirm::ReplaceConnection => ("Replace connection", "The open Oracle transaction will be rolled back after connecting to the new database.".into(), "Connect", false),
            Confirm::OpenWorkspace | Confirm::OpenWorkspaceFile => ("Open workspace", "Replace the open worksheets with another workspace?".into(), "Open Workspace", true),
            Confirm::ClearWorkspace => ("Close workspace", "Close all open worksheets?".into(), "Close Workspace", true),
            Confirm::Reload => ("Reload worksheet", "Discard the editor changes and reload the file from disk?".into(), "Reload", false),
        };
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm-sqltools")).show(context, |ui| {
            ui.set_max_width(390.0);
            ui.heading(title);
            ui.label(message);
            ui.separator();
            ui.horizontal(|ui| {
                if save && ui.button("Save").clicked() {
                    choice = Some(1);
                }
                if ui.button(accept).clicked() {
                    choice = Some(2);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(0);
                }
            });
        });
        if modal.should_close() {
            choice = Some(0);
        }
        let Some(choice) = choice else {
            return;
        };
        self.confirm = None;
        if choice == 0 {
            if matches!(confirm, Confirm::ReplaceConnection) {
                self.cancel_script_connection();
            }
            self.pending_credentials = None;
            self.pending_workspace = None;
            return;
        }
        if choice == 1 {
            let saved = match confirm {
                Confirm::Close(index) => self.save_file(index, false),
                Confirm::CloseWorksheets(keep) => self.save_worksheets(keep),
                _ => self.save_all(),
            };
            if !saved {
                return;
            }
        }
        match confirm {
            Confirm::Close(index) => self.close_document(index),
            Confirm::CloseWorksheets(keep) => self.close_worksheets(keep),
            Confirm::Exit => self.exit(context),
            Confirm::Disconnect => {
                self.submit(Task::Disconnect, "Disconnecting");
            }
            Confirm::AbandonConnection => self.abandon_connection(context),
            Confirm::RecoverConnection => self.recover_connection(context),
            Confirm::ReplaceConnection => {
                if let Some(credentials) = self.pending_credentials.take() {
                    self.connect_to(credentials);
                }
            }
            Confirm::OpenWorkspace => self.choose_workspace(),
            Confirm::OpenWorkspaceFile => {
                if let Some(path) = self.pending_workspace.take() {
                    self.open_workspace(path);
                }
            }
            Confirm::ClearWorkspace => self.clear_workspace(),
            Confirm::Reload => self.reload(),
        }
    }

    fn file_settings_dialog(&mut self, context: &Context) {
        if !self.file_settings_open {
            return;
        }
        let title = format!("File Settings — {}", self.document().name());
        self.file_settings_open = dialog_window(
            context,
            egui::Id::unique("file-settings"),
            &title,
            410.0,
            250.0,
            |ui| {
                let sheet = &self.document().sheet;
                let location = sheet.path.as_deref().map(|path| path.to_string_lossy());
                ui.label(location.as_deref().unwrap_or("Unsaved worksheet"));
                ui.separator();
                let (encoding, line_ending) = (sheet.encoding, sheet.line_ending);
                let encoding_name = editor::FILE_ENCODINGS
                    .iter()
                    .find(|(value, _)| *value == encoding)
                    .map_or("", |(_, name)| *name);
                egui::Grid::new("worksheet-file-properties")
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Encoding");
                        egui::ComboBox::from_id_salt("file-settings-encoding")
                            .selected_text(encoding_name)
                            .show_ui(ui, |ui| self.encoding_choices(ui));
                        ui.end_row();
                        ui.label("Line endings");
                        let selection = egui::ComboBox::from_id_salt("file-settings-line-ending")
                            .selected_text(line_ending.label())
                            .show_ui(ui, |ui| {
                                super::open_files::line_ending_choices(ui, line_ending)
                            });
                        if let Some(Some(action)) = selection.inner {
                            self.action(action, context);
                        }
                        ui.end_row();
                    });
            },
        );
    }

    fn settings_dialog(&mut self, context: &Context) {
        if !self.settings_open {
            return;
        }
        let mut changed = false;
        let mut theme = false;
        self.settings_open = dialog_window(
            context,
            egui::Id::unique("sqltools-settings"),
            "SQLTools Settings",
            380.0,
            460.0,
            |ui| {
                let settings = &mut self.preferences.settings;
                theme = ui.checkbox(&mut settings.dark_mode, "Dark theme").changed();
                changed |= ui
                    .add(
                        egui::Slider::new(&mut settings.editor_size, 10.0..=30.0)
                            .step_by(1.0)
                            .text("Editor font size"),
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut settings.auto_close,
                        "Automatically close brackets and quotes",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut settings.auto_surround,
                        "Surround selected text with brackets or quotes",
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::Slider::new(&mut settings.row_limit, 10..=10_000)
                            .logarithmic(true)
                            .text("Rows per fetch"),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::Slider::new(&mut settings.timeout_seconds, 1..=600)
                            .logarithmic(true)
                            .text("Oracle call timeout (s)"),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::Slider::new(&mut settings.connect_timeout_seconds, 1..=120)
                            .logarithmic(true)
                            .text("Oracle connection deadline (s)"),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::Slider::new(&mut settings.idle_probe_timeout_ms, 100..=30_000)
                            .logarithmic(true)
                            .text("Idle session check timeout (ms)"),
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut settings.use_dbms_output,
                        "Enable DBMS Output when connecting",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut settings.session_statistics,
                        "Show session statistics for each run",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut settings.autosave,
                        "Save a local workspace recovery snapshot",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut settings.keep_history,
                        "Keep SQL history between launches",
                    )
                    .changed();
                changed |= ui
                    .checkbox(&mut settings.git_context_menu, "Git file context menu")
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut settings.svn_context_menu,
                        "Subversion file context menu",
                    )
                    .changed();
                if let Some(path) = &self.storage {
                    ui.separator();
                    ui.label(RichText::new(path.display().to_string()).small());
                    if ui.small_button("Copy Settings Folder Path").clicked() {
                        context.copy_text(path.display().to_string());
                    }
                }
            },
        );
        if theme {
            apply_style(context, self.preferences.settings.dark_mode);
        }
        if changed || theme {
            self.persist_preferences();
            self.dirty_snapshot = true;
        }
    }

    fn find_dialog(&mut self, context: &Context) {
        if !self.find.open {
            return;
        }
        let mut action = None;
        self.find.open = dialog_window(
            context,
            egui::Id::unique("find-window"),
            "Find and Replace",
            300.0,
            220.0,
            |ui| {
                let mut submit_from_field = false;
                egui::Grid::new("find").num_columns(2).show(ui, |ui| {
                    let find = field(ui, "Find", &mut self.find.needle);
                    let replace = field(ui, "Replace with", &mut self.find.replace);
                    submit_from_field = (find.lost_focus() || replace.lost_focus())
                        && ui.input(|input| input.key_pressed(Key::Enter));
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.find.case_sensitive, "Match case");
                    ui.checkbox(&mut self.find.regex, "Regex");
                });
                ui.horizontal(|ui| {
                    if ui.button("Find Next").clicked() || submit_from_field {
                        action = Some(0);
                    }
                    if ui.button("Replace").clicked() {
                        action = Some(1);
                    }
                    if ui.button("Replace All").clicked() {
                        action = Some(2);
                    }
                });
                if !self.find.error.is_empty() {
                    ui.label(&self.find.error);
                }
            },
        );
        if let Some(action) = action {
            self.search_editor(action);
        }
    }

    pub(super) fn search_editor(&mut self, action: u8) {
        if self.find.needle.is_empty() {
            self.find.open = true;
            return;
        }
        let pattern = match pattern(&self.find.needle, self.find.case_sensitive, self.find.regex) {
            Ok(pattern) => pattern,
            Err(error) => {
                self.find.error = error;
                return;
            }
        };
        let replacement = self.find.replace.clone();
        let use_regex = self.find.regex;
        let document = self.document_mut();
        if action == 2 {
            let count = pattern.find_iter(&document.sheet.text).count();
            let result = if use_regex {
                pattern.replace_all(&document.sheet.text, replacement.as_str())
            } else {
                pattern.replace_all(&document.sheet.text, regex::NoExpand(&replacement))
            };
            if count > 0 {
                document.sheet.text = result.into_owned();
                document.sheet.modified = true;
                self.dirty_snapshot = true;
            }
            self.find.error = format!("{count} replacement(s).");
            return;
        }
        let text = &document.sheet.text;
        let position = crate::script::char_to_byte(
            text,
            if action == 1 {
                document.editor.selection.start
            } else {
                document.editor.selection.end
            },
        );
        let found = if action == 3 {
            let before = crate::script::char_to_byte(text, document.editor.selection.start);
            pattern
                .find_iter(text)
                .take_while(|found| found.start() < before)
                .last()
                .or_else(|| pattern.find_iter(text).last())
        } else {
            pattern
                .find_at(text, position)
                .or_else(|| pattern.find(text))
        };
        let Some(found) = found else {
            self.find.error = "No matches.".into();
            return;
        };
        let range = found.range();
        let line = text[..range.start].bytes().filter(|&b| b == b'\n').count() + 1;
        document.editor.goto = Some(line);
        if action == 1 {
            let value = if use_regex {
                pattern
                    .replace(&text[range.clone()], replacement.as_str())
                    .into_owned()
            } else {
                replacement
            };
            editor::replace_range(document, range, &value);
            self.dirty_snapshot = true;
        } else {
            document.editor.select_bytes(text, range);
        }
        self.find.open = false;
        self.find.error.clear();
    }

    pub(super) fn find_selection(&mut self, forward: bool) {
        if let Some(term) = self.document().selected_search_text() {
            self.find.needle = term;
            self.find.regex = false;
            self.search_editor(if forward { 0 } else { 3 });
        } else {
            self.find.open = true;
        }
    }

    fn goto_dialog(&mut self, context: &Context) {
        let Some(mut line) = self.jump else {
            return;
        };
        let mut accept = false;
        let open = dialog_window(
            context,
            egui::Id::unique("go-to-line"),
            "Go to Line",
            220.0,
            110.0,
            |ui| {
                let field = ui
                    .horizontal(|ui| {
                        ui.label("Line");
                        ui.add(egui::DragValue::new(&mut line).range(1..=usize::MAX))
                    })
                    .inner;
                accept = ui.button("Go").clicked()
                    || field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            },
        );
        if accept {
            self.document_mut().editor.goto = Some(line);
        }
        self.jump = if open && !accept { Some(line) } else { None };
    }

    fn find_files_dialog(&mut self, context: &Context) {
        if !self.find.files_open {
            return;
        }
        let mut start = false;
        self.find.files_open = dialog_window(
            context,
            egui::Id::unique("find-in-files"),
            "Find in Files",
            420.0,
            240.0,
            |ui| {
                let width = (ui.available_width() - 146.0).clamp(80.0, 260.0);
                ui.horizontal(|ui| {
                    ui.label("Folder");
                    ui.add(egui::TextEdit::singleline(&mut self.find.folder).desired_width(width));
                    if ui.button("Browse…").clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder()
                    {
                        self.find.folder = path.to_string_lossy().into_owned();
                    }
                });
                let needle = ui
                    .horizontal(|ui| {
                        ui.label("Find");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.find.file_needle)
                                .desired_width(width),
                        )
                    })
                    .inner;
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.find.case_sensitive, "Match case");
                    ui.checkbox(&mut self.find.regex, "Regex");
                });
                start = ui
                    .add_enabled(
                        self.file_search.is_none(),
                        egui::Button::new("Find in Files"),
                    )
                    .clicked()
                    || self.file_search.is_none()
                        && needle.lost_focus()
                        && ui.input(|input| input.key_pressed(Key::Enter));
                if !self.find.error.is_empty() {
                    ui.label(&self.find.error);
                }
            },
        );
        if !start {
            return;
        }
        let root = PathBuf::from(self.find.folder.trim());
        if !root.is_dir() {
            self.find.error = "Choose a folder to search.".into();
            return;
        }
        let pattern = match pattern(
            &self.find.file_needle,
            self.find.case_sensitive,
            self.find.regex,
        ) {
            Ok(pattern) => pattern,
            Err(error) => {
                self.find.error = error;
                return;
            }
        };
        let (send, receive) = mpsc::sync_channel(1);
        let wake = context.clone();
        match thread::Builder::new()
            .name("sqltools-file-search".into())
            .spawn(move || {
                let _ = send.send(workspace::search_files(&root, &pattern));
                wake.request_repaint();
            }) {
            Ok(_) => {
                self.file_matches.clear();
                self.file_search = Some(receive);
                self.find.files_open = false;
                self.find.error.clear();
                self.show_results = true;
                self.document_mut().results.tab = ResultTab::Find;
            }
            Err(error) => self.find.error = error.to_string(),
        }
    }
}

fn field(ui: &mut Ui, label: &str, value: &mut String) -> egui::Response {
    let label = ui.label(label);
    let response = ui
        .add(egui::TextEdit::singleline(value).desired_width(215.0))
        .labelled_by(label.id);
    ui.end_row();
    response
}

fn pattern(needle: &str, case_sensitive: bool, use_regex: bool) -> Result<Regex, String> {
    if needle.is_empty() {
        return Err("Enter a search term.".into());
    }
    let pattern = if use_regex {
        needle.to_owned()
    } else {
        regex::escape(needle)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .build()
        .map_err(|error| error.to_string())
}

#[cfg(test)]
pub(super) mod focus_tests {
    use super::*;
    use std::collections::HashSet;

    pub(in crate::ui) fn frame(
        app: &mut App,
        context: &Context,
        key: Option<(Key, egui::Modifiers)>,
    ) -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(740.0, 470.0),
            )),
            events: key
                .into_iter()
                .map(|(key, modifiers)| egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                })
                .collect(),
            ..Default::default()
        };
        let mut output = context.run_ui(raw, |ui| app.desktop(ui));
        output.textures_delta.clear();
        output
    }

    #[test]
    fn replace_with_find_open_uses_the_new_worksheet_without_changing_the_previous_one() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.document_mut().sheet.text = "select 1 from dual".into();
        app.find.open = true;
        app.find.needle = "select".into();
        app.find.replace = "SELECT".into();
        frame(&mut app, &context, None);
        app.new_document("select 2 from dual".into(), None);
        frame(&mut app, &context, None);
        app.search_editor(2);
        assert_eq!(app.documents[0].sheet.text, "select 1 from dual");
        assert_eq!(app.document().sheet.text, "SELECT 2 from dual");
    }

    #[test]
    fn tab_stays_with_the_active_dialog_and_returns_to_the_worksheet() {
        type DialogCheck = (&'static str, usize, fn(&mut App));
        let dialogs: [DialogCheck; 14] = [
            ("sqltools-settings", 12, |app| app.settings_open = true),
            ("file-settings", 3, |app| app.file_settings_open = true),
            ("find-window", 7, |app| app.find.open = true),
            ("find-in-files", 6, |app| app.find.files_open = true),
            ("go-to-line", 3, |app| app.jump = Some(12)),
            ("sql-format-settings", 8, |app| {
                app.format_options = Some(Default::default())
            }),
            ("schema-extraction-settings", 5, |app| {
                app.extraction_options = Some(Default::default())
            }),
            ("statistics-configuration", 6, App::open_statistics_settings),
            ("print-dialog", 8, |app| {
                app.open_print_dialog(
                    &Context::default(),
                    crate::ui::print_dialog::PrintTarget::Worksheet,
                    crate::ui::print_dialog::PrintMode::Setup,
                );
            }),
            ("worksheet-diff", 3, App::open_diff),
            ("split-lines", 5, |app| {
                let document = app.document_mut();
                document.sheet.text = "SELECT id FROM table_name".into();
                document.editor.select_bytes(&document.sheet.text, 0..9);
                app.open_split_lines();
            }),
            ("sqltools-help", 1, |app| app.help_open = true),
            ("about-sqltools", 1, |app| app.about_open = true),
            ("cell-view-test", 2, |app| {
                app.cell_view = Some(("Cell navigation test".into(), "<row>test</row>".into()))
            }),
        ];
        for (dialog, minimum, open) in dialogs {
            let context = Context::default();
            let mut app = App::initialize(&context, None, Vec::new());
            frame(&mut app, &context, None);
            app.document().focus_editor(&context);
            frame(&mut app, &context, None);
            assert!(app.document().editor_focused(&context));
            open(&mut app);
            frame(&mut app, &context, None);
            frame(&mut app, &context, None);
            let mut visited = HashSet::new();
            for modifiers in [egui::Modifiers::NONE, egui::Modifiers::SHIFT] {
                for _ in 0..20 {
                    frame(&mut app, &context, Some((Key::Tab, modifiers)));
                    frame(&mut app, &context, None);
                    let Some(focused) = context.memory(|memory| memory.focused()) else {
                        continue;
                    };
                    let response = context.read_response(focused).unwrap();
                    let modal_id = if dialog == "cell-view-test" {
                        egui::Id::unique(("cell-value", "Cell navigation test"))
                    } else {
                        egui::Id::unique(dialog)
                    };
                    assert_eq!(response.layer_id.id, modal_id, "{dialog}");
                    assert!(response.enabled(), "{dialog}");
                    assert!(
                        response.interact_rect.is_positive(),
                        "{dialog}: focus was clipped"
                    );
                    visited.insert(focused);
                }
            }
            assert!(
                visited.len() >= minimum,
                "{dialog} visited only {} controls",
                visited.len()
            );
            frame(
                &mut app,
                &context,
                Some((Key::Escape, egui::Modifiers::NONE)),
            );
            frame(&mut app, &context, None);
            frame(&mut app, &context, None);
            assert!(app.document().editor_focused(&context), "{dialog}");
        }
    }
}
