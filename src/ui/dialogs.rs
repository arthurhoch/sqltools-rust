use std::{path::PathBuf, sync::mpsc, thread};

use eframe::egui::{self, Context, Key, RichText, Ui};
use regex::{Regex, RegexBuilder};
use zeroize::Zeroizing;

use crate::{
    oracle::{Credentials, Profile, Role, Target, Task},
    workspace,
};

use super::{App, Confirm, ResultTab, apply_style, editor};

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
        self.confirm_dialog(context);
        self.settings_dialog(context);
        self.find_dialog(context);
        self.find_files_dialog(context);
        self.goto_dialog(context);
        if let Some((title, value)) = &self.cell_view {
            let mut open = true;
            egui::Window::new(title)
                .open(&mut open)
                .default_width(560.0)
                .show(context, |ui| {
                    if ui.button("Copy").clicked() {
                        context.copy_text(value.clone());
                    }
                    egui::ScrollArea::both().max_height(350.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(value).monospace()).selectable(true));
                    });
                });
            if !open {
                self.cell_view = None;
            }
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

    fn connection_dialog(&mut self, context: &Context) {
        if !self.connect.open {
            return;
        }
        enum Click {
            Connect,
            Save,
            Remove,
        }
        let mut open = true;
        let mut clicked = None;
        let dialog = &mut self.connect;
        if dialog.port.is_empty() {
            dialog.port = dialog.profile.port.to_string();
        }
        egui::Window::new("Connect to Oracle")
            .open(&mut open)
            .resizable(false)
            .default_width(430.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Saved profiles");
                    egui::ComboBox::from_id_salt("profiles")
                        .width(240.0)
                        .selected_text(if dialog.profile.name.is_empty() {
                            "New connection"
                        } else {
                            dialog.profile.name.as_str()
                        })
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(dialog.profile.name.is_empty(), "New connection")
                                .clicked()
                            {
                                dialog.profile = Profile::default();
                                dialog.port = "1521".into();
                                dialog.password = Zeroizing::default();
                            }
                            for profile in &self.preferences.profiles {
                                if ui
                                    .selectable_label(
                                        dialog.profile.name == profile.name,
                                        &profile.name,
                                    )
                                    .clicked()
                                {
                                    dialog.profile = profile.clone();
                                    dialog.port = profile.port.to_string();
                                    dialog.password = Zeroizing::default();
                                }
                            }
                        });
                });
                ui.separator();
                egui::Grid::new("oracle-connect-fields")
                    .num_columns(2)
                    .spacing([15.0, 7.0])
                    .show(ui, |ui| {
                        field(ui, "Profile name", &mut dialog.profile.name);
                        field(ui, "Username", &mut dialog.profile.username);
                        ui.label("Password");
                        ui.add(
                            egui::TextEdit::singleline(&mut *dialog.password)
                                .password(true)
                                .desired_width(260.0),
                        );
                        ui.end_row();
                        ui.label("Connect using");
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut dialog.profile.target,
                                Target::Service,
                                "Service",
                            );
                            ui.selectable_value(&mut dialog.profile.target, Target::Sid, "SID");
                            ui.selectable_value(&mut dialog.profile.target, Target::Tns, "TNS");
                        });
                        ui.end_row();
                        if dialog.profile.target != Target::Tns {
                            field(ui, "Host", &mut dialog.profile.host);
                            field(ui, "Port", &mut dialog.port);
                        }
                        let database = match dialog.profile.target {
                            Target::Service => "Service name",
                            Target::Sid => "SID",
                            Target::Tns => "Alias / descriptor",
                        };
                        field(ui, database, &mut dialog.profile.database);
                        ui.label("Role");
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut dialog.profile.role, Role::Normal, "Normal");
                            ui.selectable_value(&mut dialog.profile.role, Role::Sysdba, "SYSDBA");
                            ui.selectable_value(&mut dialog.profile.role, Role::Sysoper, "SYSOPER");
                        });
                        ui.end_row();
                    });
                ui.collapsing("Advanced", |ui| {
                    ui.checkbox(&mut dialog.profile.read_only, "Read-only session");
                    if dialog.profile.target != Target::Tns {
                        ui.checkbox(&mut dialog.profile.tcps, "TCPS");
                    }
                    egui::Grid::new("oracle-connect-advanced")
                        .num_columns(2)
                        .show(ui, |ui| {
                            field(ui, "TNS_ADMIN", &mut dialog.profile.tns_admin);
                            field(ui, "Wallet directory", &mut dialog.profile.wallet);
                        });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    let port_valid = dialog.profile.target == Target::Tns
                        || dialog.port.parse::<u16>().is_ok_and(|port| port > 0);
                    let valid = port_valid
                        && !dialog.profile.username.trim().is_empty()
                        && !dialog.profile.database.trim().is_empty();
                    if ui
                        .add_enabled(valid && self.job.is_none(), egui::Button::new("Connect"))
                        .clicked()
                    {
                        clicked = Some(Click::Connect);
                    }
                    if ui
                        .add_enabled(
                            valid && !dialog.profile.name.trim().is_empty(),
                            egui::Button::new("Save Profile"),
                        )
                        .clicked()
                    {
                        clicked = Some(Click::Save);
                    }
                    if ui
                        .add_enabled(
                            self.preferences
                                .profiles
                                .iter()
                                .any(|profile| profile.name == dialog.profile.name),
                            egui::Button::new("Remove Profile"),
                        )
                        .clicked()
                    {
                        clicked = Some(Click::Remove);
                    }
                });
            });
        if !open {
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
        }
    }

    fn confirm_dialog(&mut self, context: &Context) {
        let Some(confirm) = self.confirm else {
            return;
        };
        let (title, message, accept, save) = match confirm {
            Confirm::Close(index) => ("Close worksheet", format!("Save changes to {}?", self.documents[index].name()), "Discard", true),
            Confirm::Exit if self.job.is_some() => ("Exit SQLTools", "An Oracle call is still running. Its outcome may be unknown.".into(), "Exit", false),
            Confirm::Exit if self.session.pending_transaction => ("Exit SQLTools", "The open Oracle transaction will be rolled back on disconnect.".into(), "Exit", false),
            Confirm::Exit => ("Exit SQLTools", "Save modified worksheets before exiting?".into(), "Exit", true),
            Confirm::Disconnect => ("Disconnect", "Disconnect and roll back the open transaction?".into(), "Disconnect", false),
            Confirm::ReplaceConnection => ("Replace connection", "The open Oracle transaction will be rolled back after connecting to the new database.".into(), "Connect", false),
            Confirm::OpenWorkspace => ("Open workspace", "Replace the open worksheets with another workspace?".into(), "Open Workspace", true),
            Confirm::ClearWorkspace => ("Close workspace", "Close all open worksheets?".into(), "Close Workspace", true),
            Confirm::Reload => ("Reload worksheet", "Discard the editor changes and reload the file from disk?".into(), "Reload", false),
        };
        let mut choice = None;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .default_width(330.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(context, |ui| {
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
        let Some(choice) = choice else {
            return;
        };
        self.confirm = None;
        if choice == 0 {
            self.pending_credentials = None;
            return;
        }
        if choice == 1 {
            let saved = match confirm {
                Confirm::Close(index) => self.save_file(index, false),
                _ => self.save_all(),
            };
            if !saved {
                return;
            }
        }
        match confirm {
            Confirm::Close(index) => self.close_document(index),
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

    fn search_editor(&mut self, action: u8) {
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
        let Some(found) = pattern
            .find_at(text, position)
            .or_else(|| pattern.find(text))
        else {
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
