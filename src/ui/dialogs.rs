mod cell_preview;

use std::{path::PathBuf, sync::mpsc, thread};

use eframe::egui::{self, Context, Key, RichText, Ui};
use regex::{Regex, RegexBuilder};
use zeroize::Zeroizing;

use crate::{
    oracle::{Credentials, Profile, Role, Target, Task},
    workspace,
};

use super::{Action, App, Confirm, ResultTab, apply_style, editor};

#[derive(Default)]
pub(super) struct ConnectDialog {
    pub open: bool,
    profile: Profile,
    password: Zeroizing<String>,
    port: String,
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
    pub(super) fn dialogs(&mut self, context: &Context) {
        self.connection_dialog(context);
        if self.confirm.is_none() {
            self.substitution_dialog(context);
        }
        self.confirm_dialog(context);
        self.settings_dialog(context);
        self.format_settings_dialog(context);
        self.find_dialog(context);
        self.find_files_dialog(context);
        self.goto_dialog(context);
        self.help_dialog(context);
        if let Some((title, value)) = &self.cell_view
            && !cell_preview::show(context, title, value)
        {
            self.cell_view = None;
        }
        egui::Window::new("About SQLTools")
            .open(&mut self.about_open)
            .resizable(false)
            .show(context, |ui| {
                ui.heading("SQLTools Rust");
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.label("Native Oracle worksheet and object browser.");
                ui.separator();
                ui.label("Based on SQLTools by Aleksey Kochetov and contributors.");
                ui.label("Oracle thin driver shared with DB MCP.");
                ui.label("GNU General Public License v3");
            });
    }

    fn format_settings_dialog(&mut self, context: &Context) {
        let Some(options) = &mut self.format_options else {
            return;
        };
        let mut apply = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("sql-format-settings")).show(context, |ui| {
            ui.heading("SQL and PL/SQL Format Settings");
            ui.add(egui::Slider::new(&mut options.indent_width, 1..=8).text("Indent width"));
            ui.add(egui::Slider::new(&mut options.line_width, 40..=240).text("Line width"));
            ui.add(
                egui::Slider::new(&mut options.items_per_row, 1..=16).text("List items per line"),
            );
            ui.checkbox(
                &mut options.linked_merge_lists,
                "Align MERGE INSERT column and value lists",
            );
            ui.checkbox(
                &mut options.keep_first_projection_inline,
                "Keep the first SELECT item on the first line",
            );
            ui.checkbox(
                &mut options.lowercase_aliases,
                "Lowercase explicit unquoted aliases",
            );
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
        egui::Window::new("SQLTools Help")
            .open(&mut self.help_open)
            .default_width(480.0)
            .show(context, |ui| {
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    ui.heading("Worksheet");
                    egui::Grid::new("help-worksheet-shortcuts").striped(true).show(ui, |ui| {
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
                        ] {
                            ui.monospace(shortcut);
                            ui.label(action);
                            ui.end_row();
                        }
                    });
                    ui.separator();
                    ui.heading("SQL*Plus commands");
                    ui.label("End an anonymous or stored PL/SQL block with a slash on its own line. Use Bind Variables to enter values for :name.");
                    ui.label("REM, PROMPT, DEFINE, UNDEFINE, VAR, PRINT, EXEC, CONNECT, DISCONNECT, SET DEFINE, SET SERVEROUTPUT, SHOW USER");
                    ui.separator();
                    ui.heading("Workspaces");
                    ui.label("Open .oe-workspace and .oe-snapshot files from File → Workspace. Save sessions with the current worksheet text using Workspace or Snapshot.");
                });
            });
    }

    fn connection_dialog(&mut self, context: &Context) {
        if !self.connect.open {
            return;
        }
        enum Click {
            Connect,
            Test,
            Save,
            Remove,
            Import,
        }
        let mut open = true;
        let mut clicked = None;
        let dialog = &mut self.connect;
        if dialog.port.is_empty() {
            dialog.port = dialog.profile.port.to_string();
        }
        egui::Window::new("Connect")
            .open(&mut open)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(context, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(370.0);
                        egui::Frame::new()
                            .fill(ui.visuals().extreme_bg_color)
                            .stroke(ui.visuals().window_stroke)
                            .show(ui, |ui| {
                                use egui_extras::{Column, TableBuilder};
                                TableBuilder::new(ui)
                                    .id_salt("connection-profiles")
                                    .striped(true)
                                    .column(Column::initial(110.0).resizable(true))
                                    .column(Column::initial(90.0).resizable(true))
                                    .column(Column::remainder())
                                    .min_scrolled_height(260.0)
                                    .max_scroll_height(260.0)
                                    .header(18.0, |mut header| {
                                        for column in ["Tag", "User", "Database"] {
                                            header.col(|ui| {
                                                ui.label(column);
                                            });
                                        }
                                    })
                                    .body(|body| {
                                        body.rows(
                                            18.0,
                                            self.preferences.profiles.len(),
                                            |mut row| {
                                                let profile =
                                                    &self.preferences.profiles[row.index()];
                                                let mut selected = false;
                                                for field in [
                                                    &profile.name,
                                                    &profile.username,
                                                    &profile.database,
                                                ] {
                                                    row.col(|ui| {
                                                        selected |= ui
                                                            .selectable_label(
                                                                dialog.profile.name == profile.name,
                                                                field,
                                                            )
                                                            .clicked();
                                                    });
                                                }
                                                if selected {
                                                    dialog.profile = profile.clone();
                                                    dialog.port = profile.port.to_string();
                                                    dialog.password = Zeroizing::default();
                                                }
                                            },
                                        );
                                    });
                            });
                        ui.horizontal(|ui| {
                            if ui.small_button("New Profile").clicked() {
                                dialog.profile = Profile::default();
                                dialog.port = "1521".into();
                                dialog.password = Zeroizing::default();
                            }
                            if ui.small_button("Import Profiles…").clicked() {
                                clicked = Some(Click::Import);
                            }
                        });
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        egui::Grid::new("oracle-connect-fields")
                            .num_columns(2)
                            .spacing([8.0, 6.0])
                            .show(ui, |ui| {
                                connect_field(ui, "Tag", &mut dialog.profile.name, true);
                                connect_field(ui, "User", &mut dialog.profile.username, true);
                                ui.label("Password");
                                ui.add(
                                    egui::TextEdit::singleline(&mut *dialog.password)
                                        .password(true)
                                        .desired_width(144.0),
                                );
                                ui.end_row();
                                let direct = dialog.profile.target != Target::Tns;
                                if !direct {
                                    connect_field(ui, "TNS", &mut dialog.profile.database, true);
                                }
                                ui.label("");
                                let mut bypass = direct;
                                if ui.checkbox(&mut bypass, "Bypass tnsnames.ora").changed() {
                                    dialog.profile.target =
                                        if bypass { Target::Service } else { Target::Tns };
                                }
                                ui.end_row();
                                connect_field(ui, "Host", &mut dialog.profile.host, direct);
                                connect_field(ui, "TCP Port", &mut dialog.port, direct);
                                let database = if dialog.profile.target == Target::Sid {
                                    "SID"
                                } else {
                                    "Service name"
                                };
                                if direct {
                                    connect_field(ui, database, &mut dialog.profile.database, true);
                                }
                                let mut service = dialog.profile.target == Target::Service;
                                ui.label("");
                                if ui
                                    .add_enabled(
                                        direct,
                                        egui::Checkbox::new(
                                            &mut service,
                                            "Use Service instead of SID",
                                        ),
                                    )
                                    .changed()
                                {
                                    dialog.profile.target = if service {
                                        Target::Service
                                    } else {
                                        Target::Sid
                                    };
                                }
                                ui.end_row();
                                ui.label("Mode");
                                egui::ComboBox::from_id_salt("connection-mode")
                                    .width(140.0)
                                    .selected_text(role_label(dialog.profile.role))
                                    .show_ui(ui, |ui| {
                                        for role in [Role::Normal, Role::Sysdba, Role::Sysoper] {
                                            ui.selectable_value(
                                                &mut dialog.profile.role,
                                                role,
                                                role_label(role),
                                            );
                                        }
                                    });
                                ui.end_row();
                                ui.label("");
                                ui.checkbox(&mut dialog.profile.read_only, "Read Only");
                                ui.end_row();
                            });
                        let port_valid = dialog.profile.target == Target::Tns
                            || dialog.port.parse::<u16>().is_ok_and(|port| port > 0);
                        let valid = port_valid
                            && !dialog.profile.username.trim().is_empty()
                            && !dialog.profile.database.trim().is_empty();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    valid && self.job.is_none(),
                                    egui::Button::new("Connect"),
                                )
                                .clicked()
                            {
                                clicked = Some(Click::Connect);
                            }
                            if ui
                                .add_enabled(
                                    valid && !dialog.profile.name.trim().is_empty(),
                                    egui::Button::new("Save"),
                                )
                                .clicked()
                            {
                                clicked = Some(Click::Save);
                            }
                            if ui.button("Close").clicked() {
                                dialog.open = false;
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(valid && self.job.is_none(), egui::Button::new("Test"))
                                .clicked()
                            {
                                clicked = Some(Click::Test);
                            }
                            if ui
                                .add_enabled(
                                    self.preferences
                                        .profiles
                                        .iter()
                                        .any(|profile| profile.name == dialog.profile.name),
                                    egui::Button::new("Delete"),
                                )
                                .clicked()
                            {
                                clicked = Some(Click::Remove);
                            }
                        });
                        ui.collapsing("Settings…", |ui| {
                            if dialog.profile.target != Target::Tns {
                                ui.checkbox(&mut dialog.profile.tcps, "TCPS");
                            }
                            egui::Grid::new("oracle-connect-advanced")
                                .num_columns(2)
                                .show(ui, |ui| {
                                    connect_field(
                                        ui,
                                        "TNS_ADMIN",
                                        &mut dialog.profile.tns_admin,
                                        true,
                                    );
                                    connect_field(ui, "Wallet", &mut dialog.profile.wallet, true);
                                });
                        });
                    });
                });
                ui.separator();
                ui.label(&self.output_status);
            });
        if !open || !dialog.open {
            self.connect.password = Zeroizing::default();
            self.connect.open = false;
        }
        let Some(clicked) = clicked else {
            return;
        };
        let profile = &mut self.connect.profile;
        if let Ok(port) = self.connect.port.parse() {
            profile.port = port;
        }
        profile.name = profile.name.trim().to_owned();
        match clicked {
            Click::Connect => {
                let credentials = Credentials {
                    profile: profile.clone(),
                    password: std::mem::take(&mut self.connect.password),
                };
                if self.session.pending_transaction {
                    self.connect.open = false;
                    self.pending_credentials = Some(credentials);
                    self.confirm = Some(Confirm::ReplaceConnection);
                } else {
                    self.connect_to(credentials);
                }
            }
            Click::Test => {
                let credentials = Credentials {
                    profile: profile.clone(),
                    password: Zeroizing::new(self.connect.password.to_string()),
                };
                self.submit(
                    Task::TestConnection {
                        credentials,
                        timeout: self.preferences.settings.timeout_seconds,
                    },
                    "Testing connection",
                );
            }
            Click::Save => {
                self.preferences
                    .profiles
                    .retain(|existing| existing.name != profile.name);
                self.preferences.profiles.push(profile.clone());
                self.preferences
                    .profiles
                    .sort_by(|left, right| left.name.cmp(&right.name));
                self.persist_preferences();
                self.notice("Connection profile saved.");
            }
            Click::Remove => {
                self.preferences
                    .profiles
                    .retain(|existing| existing.name != profile.name);
                self.persist_preferences();
                self.notice("Connection profile removed.");
            }
            Click::Import => self.import_profiles(),
        }
    }

    fn import_profiles(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("SQLTools connections", &["xml"])
            .pick_file()
        else {
            return;
        };
        match crate::legacy::read_profiles(&path) {
            Ok(profiles) => {
                let count = profiles.len();
                for mut profile in profiles {
                    let base = profile.name.clone();
                    let mut duplicate = 1;
                    while self
                        .preferences
                        .profiles
                        .iter()
                        .any(|existing| existing.name == profile.name)
                    {
                        duplicate += 1;
                        profile.name = format!("{base} ({duplicate})");
                    }
                    self.preferences.profiles.push(profile);
                }
                self.preferences
                    .profiles
                    .sort_by(|left, right| left.name.cmp(&right.name));
                self.persist_preferences();
                self.notice(format!(
                    "Imported {count} profile(s). Enter the passwords when connecting."
                ));
            }
            Err(error) => self.notice(format!("Could not import profiles: {error}")),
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

    fn settings_dialog(&mut self, context: &Context) {
        let mut changed = false;
        let mut theme = false;
        egui::Window::new("SQLTools Settings")
            .open(&mut self.settings_open)
            .default_width(380.0)
            .show(context, |ui| {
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
                if let Some(path) = &self.storage {
                    ui.separator();
                    ui.label(RichText::new(path.display().to_string()).small());
                    if ui.small_button("Copy Settings Folder Path").clicked() {
                        context.copy_text(path.display().to_string());
                    }
                }
            });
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
        let mut open = true;
        egui::Window::new("Find and Replace")
            .open(&mut open)
            .resizable(false)
            .show(context, |ui| {
                egui::Grid::new("find").num_columns(2).show(ui, |ui| {
                    field(ui, "Find", &mut self.find.needle);
                    field(ui, "Replace with", &mut self.find.replace);
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.find.case_sensitive, "Match case");
                    ui.checkbox(&mut self.find.regex, "Regex");
                });
                ui.horizontal(|ui| {
                    if ui.button("Find Next").clicked()
                        || ui.input(|input| input.key_pressed(Key::Enter))
                    {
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
            });
        self.find.open = open;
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

    fn goto_dialog(&mut self, context: &Context) {
        let Some(mut line) = self.jump else {
            return;
        };
        let mut open = true;
        let mut accept = false;
        egui::Window::new("Go to Line")
            .open(&mut open)
            .resizable(false)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Line");
                    ui.add(egui::DragValue::new(&mut line).range(1..=usize::MAX));
                });
                accept =
                    ui.button("Go").clicked() || ui.input(|input| input.key_pressed(Key::Enter));
            });
        if accept {
            self.document_mut().editor.goto = Some(line);
        }
        self.jump = if open && !accept { Some(line) } else { None };
    }

    fn find_files_dialog(&mut self, context: &Context) {
        if !self.find.files_open {
            return;
        }
        let mut open = true;
        let mut start = false;
        egui::Window::new("Find in Files")
            .open(&mut open)
            .default_width(420.0)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Folder");
                    ui.add(egui::TextEdit::singleline(&mut self.find.folder).desired_width(260.0));
                    if ui.button("Browse…").clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder()
                    {
                        self.find.folder = path.to_string_lossy().into_owned();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Find");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.find.file_needle).desired_width(285.0),
                    );
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.find.case_sensitive, "Match case");
                    ui.checkbox(&mut self.find.regex, "Regex");
                });
                start = ui
                    .add_enabled(
                        self.file_search.is_none(),
                        egui::Button::new("Find in Files"),
                    )
                    .clicked();
                if !self.find.error.is_empty() {
                    ui.label(&self.find.error);
                }
            });
        self.find.files_open = open;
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

fn field(ui: &mut Ui, label: &str, value: &mut String) {
    ui.label(label);
    ui.add(egui::TextEdit::singleline(value).desired_width(260.0));
    ui.end_row();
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

fn connect_field(ui: &mut Ui, label: &str, value: &mut String, enabled: bool) {
    ui.label(label);
    ui.add_enabled(
        enabled,
        egui::TextEdit::singleline(value).desired_width(144.0),
    );
    ui.end_row();
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::Normal => "Normal",
        Role::Sysdba => "SYSDBA",
        Role::Sysoper => "SYSOPER",
    }
}
