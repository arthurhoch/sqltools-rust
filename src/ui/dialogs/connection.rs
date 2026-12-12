mod layout;
pub(super) mod transfer;

use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

use eframe::egui::{self, Align, Context, Rect, vec2};
use zeroize::{Zeroize, Zeroizing};

use crate::oracle::{Credentials, Profile, Target, Task};

use super::super::{App, Confirm};
use layout::{
    DialogLayout, ProfileList, form, password_id, profile_actions, profile_table, text_field,
};

const PASSWORD_SERVICE: &str = "net.sqltools.sqltools-rust.oracle";

pub(in crate::ui) struct ConnectDialog {
    pub open: bool,
    pub connecting: bool,
    attempted_profile: Option<String>,
    save_after_login: bool,
    connected_profile: Option<String>,
    reconnect_profile: Option<String>,
    reconnecting_profile: bool,
    selected: Option<String>,
    profiles: ProfileList,
    profile: Profile,
    password: Zeroizing<String>,
    revealed: Option<Zeroizing<String>>,
    remember: bool,
    port: String,
    tns: String,
    direct_database: String,
    advanced: Option<ConnectionSettings>,
    delete: bool,
    nested_return_focus: Option<egui::Id>,
    pending: Option<Receiver<VaultCompletion>>,
    dirty_password_undo: bool,
}

impl Default for ConnectDialog {
    fn default() -> Self {
        let profile = Profile::default();
        Self {
            open: false,
            connecting: false,
            attempted_profile: None,
            save_after_login: false,
            connected_profile: None,
            reconnect_profile: None,
            reconnecting_profile: false,
            selected: None,
            profiles: ProfileList::default(),
            port: profile.port.to_string(),
            direct_database: profile.database.clone(),
            profile,
            password: Zeroizing::default(),
            revealed: None,
            remember: false,
            tns: String::new(),
            advanced: None,
            delete: false,
            nested_return_focus: None,
            pending: None,
            dirty_password_undo: false,
        }
    }
}

impl ConnectDialog {
    pub(in crate::ui) fn waiting_for_vault(&self) -> bool {
        self.pending.is_some()
    }

    pub(in crate::ui) fn forget_session_profile(&mut self) {
        self.connected_profile = None;
        self.reconnect_profile = None;
    }

    pub(in crate::ui) fn clear(&mut self) {
        self.clear_password();
        self.open = false;
        self.reconnecting_profile = false;
        self.connecting = false;
        self.attempted_profile = None;
        self.save_after_login = false;
        self.advanced = None;
        self.delete = false;
        self.nested_return_focus = None;
    }

    fn clear_password(&mut self) {
        self.password.zeroize();
        self.revealed = None;
        self.dirty_password_undo = true;
    }

    fn new_profile(&mut self, remember: bool) {
        self.clear_password();
        self.profile = Profile::default();
        self.port = self.profile.port.to_string();
        self.direct_database.clone_from(&self.profile.database);
        self.tns.clear();
        self.selected = None;
        self.remember = remember;
    }

    fn select(&mut self, profile: &Profile, remember: bool) {
        self.clear_password();
        self.profile = profile.clone();
        self.selected = Some(profile.name.clone());
        self.port = profile.port.to_string();
        if profile.target == Target::Tns {
            self.tns.clone_from(&profile.database);
            self.direct_database.clear();
        } else {
            self.direct_database.clone_from(&profile.database);
            self.tns.clear();
        }
        self.remember = remember;
    }

    fn candidate(&self) -> Option<Profile> {
        let mut profile = self.profile.clone();
        profile.name = profile.name.trim().to_owned();
        profile.username = profile.username.trim().to_owned();
        if profile.target == Target::Tns {
            profile.database = self.tns.trim().to_owned();
        } else {
            profile.port = self.port.parse().ok()?;
            profile.host = profile.host.trim().to_owned();
            if profile.port == 0 || profile.host.is_empty() {
                return None;
            }
            profile.database = self.direct_database.trim().to_owned();
        }
        (!profile.username.is_empty() && !profile.database.is_empty()).then_some(profile)
    }

    fn flush_password_undo(&mut self, context: &Context) {
        if self.dirty_password_undo {
            if let Some(mut state) = egui::TextEdit::load_state(context, password_id()) {
                state.clear_undoer();
                state.store(context, password_id());
            }
            self.dirty_password_undo = false;
        }
    }
}

#[derive(Clone, Copy)]
enum Click {
    Connect,
    Test,
    Save,
    SaveAs,
    Delete,
    Close,
    New,
    Import,
    Export,
    Filters,
    Reveal,
    CopyPassword,
    CopySqlPlus,
    Settings,
}

struct ConnectionSettings {
    tns_admin: String,
    wallet: String,
    tcps: bool,
    remember_passwords: bool,
}

#[derive(Clone, Copy)]
enum Login {
    Connect,
    Test,
}

struct ProfileEdit {
    original: Option<String>,
    profile: Option<Profile>,
    password_key: Option<String>,
    after_login: bool,
}

enum VaultCompletion {
    Login(Login, Profile, keyring::Result<Zeroizing<String>>),
    Reveal(String, keyring::Result<Zeroizing<String>>),
    Save(Box<ProfileEdit>, keyring::Result<()>),
    Cleanup(keyring::Result<()>),
}

impl App {
    pub(in crate::ui) fn connection_started(&mut self, tag: String) {
        self.connect.connecting = true;
        self.connect.attempted_profile = Some(tag);
    }

    pub(in crate::ui) fn connection_failed(&mut self) {
        self.connect.connecting = false;
        self.connect.attempted_profile = None;
        self.connect.save_after_login = false;
    }

    pub(in crate::ui) fn connection_succeeded(&mut self, context: &Context) {
        let tag = self.connect.attempted_profile.take();
        let saved_on_login = self.connect.save_after_login;
        if saved_on_login {
            self.save_profile(context, false);
        }
        self.connect.clear();
        self.connect.forget_session_profile();
        if saved_on_login {
            self.connect.connected_profile.clone_from(&tag);
        }
        if let Some(tag) = tag
            && self
                .preferences
                .profiles
                .iter()
                .any(|profile| profile.name == tag)
        {
            self.connect.connected_profile = Some(tag.clone());
            let usage = self.preferences.profile_activity.entry(tag).or_default();
            usage.count = usage.count.saturating_add(1);
            usage.last_used = time::OffsetDateTime::now_local()
                .unwrap()
                .format(&time::macros::format_description!(
                    "[year]-[month]-[day] [hour]:[minute]"
                ))
                .unwrap();
            self.dirty_snapshot = true;
        }
    }

    pub(in crate::ui) fn reconnect_updated_profile(&mut self, context: &Context) -> bool {
        let Some(tag) = &self.connect.reconnect_profile else {
            return false;
        };
        let Some(profile) = self
            .preferences
            .profiles
            .iter()
            .find(|profile| &profile.name == tag)
        else {
            self.connect.reconnect_profile = None;
            return false;
        };
        let saved = self.preferences.profile_passwords.contains_key(tag);
        self.connect.select(
            profile,
            saved || self.preferences.settings.remember_connection_passwords,
        );
        self.connect.open = true;
        self.connect.reconnecting_profile = true;
        if saved {
            self.begin_login(context, Login::Connect);
        }
        true
    }

    pub(in crate::ui) fn open_connection_dialog(&mut self) {
        if self.connect.selected.is_none() {
            let remember = self.preferences.settings.remember_connection_passwords;
            if let Some(recent) = self
                .preferences
                .profiles
                .iter()
                .filter_map(|profile| {
                    let usage = self.preferences.profile_activity.get(&profile.name)?;
                    Some((profile, &usage.last_used))
                })
                .max_by(|(_, left), (_, right)| left.cmp(right))
                .map(|(profile, _)| profile)
            {
                self.connect.select(
                    recent,
                    remember
                        || self
                            .preferences
                            .profile_passwords
                            .contains_key(&recent.name),
                );
            } else {
                self.connect.remember = remember;
            }
        }
        self.connect.open = true;
    }

    pub(in crate::ui) fn collect_connection_password(&mut self, context: &Context) {
        self.connect.flush_password_undo(context);
        let Some(receiver) = self.connect.pending.as_ref() else {
            return;
        };
        let response = match receiver.try_recv() {
            Ok(response) => response,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.connect.pending = None;
                self.notice("The credential store worker stopped.");
                return;
            }
        };
        self.connect.pending = None;
        match response {
            VaultCompletion::Login(login, profile, Ok(password)) if self.connect.open => {
                self.submit_login(login, Credentials { profile, password });
            }
            VaultCompletion::Reveal(key, Ok(password)) if self.connect.open => {
                if self.matching_password_key() == Some(key.as_str()) {
                    self.connect.revealed = Some(password);
                    self.notice("Saved password is visible.");
                }
            }
            VaultCompletion::Login(_, _, Err(error)) | VaultCompletion::Reveal(_, Err(error)) => {
                self.notice(vault_message(&error));
            }
            VaultCompletion::Save(edit, Ok(())) => self.commit_profile_edit(context, *edit, true),
            VaultCompletion::Save(_, Err(error)) => self.notice(vault_message(&error)),
            VaultCompletion::Cleanup(Err(error)) => self.notice(vault_message(&error)),
            _ => {}
        }
    }

    pub(super) fn connection_dialog(&mut self, context: &Context) {
        if !self.connect.open || self.confirm.is_some() {
            return;
        }
        let screen = context.content_rect();
        let layout = DialogLayout::new(screen.width());
        let max_height = (screen.height() - 74.0).max(100.0);
        let saved = self.matching_password_key().is_some();
        if !saved && self.connect.password.is_empty() {
            self.connect.revealed = None;
        }
        let vault_busy = self.connect.waiting_for_vault();
        let busy = self.connect.connecting || vault_busy;
        let allow_busy_login =
            self.script_connect_line.is_some() || self.connect.reconnecting_profile;
        let mut close = false;
        let mut chosen = None;
        let mut action = None;
        let width = layout.width.min((screen.width() - 20.0).max(100.0));
        let id = egui::Id::unique("oracle-connect-dialog");
        if self.connect.advanced.is_none()
            && !self.connect.delete
            && context.memory(|memory| memory.top_modal_layer().is_none_or(|layer| layer.id == id))
            && let Some(focused) = self.connect.nested_return_focus.take()
        {
            context.memory_mut(|memory| memory.request_focus(focused));
        }
        let size = vec2(width + 16.0, max_height.min(layout.height) + 62.0);
        let area = egui::Area::new(id)
            .kind(egui::UiKind::Modal)
            .order(egui::Order::Foreground)
            .sense(egui::Sense::hover())
            .fixed_pos(screen.center() - size / 2.0)
            .constrain_to(screen)
            .default_size(size);
        let modal = egui::Modal::new(id)
            .area(area)
            .backdrop_color(egui::Color32::from_black_alpha(24))
            .show(context, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(width, 20.0),
                    egui::Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(egui::RichText::new("Connect").strong());
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            close = ui
                                .add_enabled(
                                    !vault_busy,
                                    egui::Button::new("×").sense(egui::Sense::CLICK),
                                )
                                .clicked();
                        });
                    },
                );
                ui.separator();
                egui::ScrollArea::both()
                    .max_height(max_height)
                    .max_width(width)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let (body, _) = ui.allocate_exact_size(
                            vec2(layout.width, layout.height),
                            egui::Sense::hover(),
                        );
                        ui.add_enabled_ui(!busy, |ui| {
                            chosen = profile_table(
                                ui,
                                layout.profile_area(body),
                                &self.preferences.profiles,
                                &self.preferences.profile_activity,
                                self.connect.selected.as_deref(),
                                self.job.is_none(),
                                &mut self.connect.profiles,
                            );
                            action = form(
                                ui,
                                body,
                                layout,
                                &mut self.connect,
                                saved,
                                self.job.is_none(),
                                allow_busy_login,
                            );
                            action = profile_actions(
                                ui,
                                body,
                                layout,
                                self.connect.selected.is_some()
                                    && self
                                        .connect
                                        .candidate()
                                        .is_some_and(|profile| !profile.name.is_empty()),
                                !self.preferences.profiles.is_empty(),
                                self.connect.profiles.show_filters,
                            )
                            .or(action);
                        });
                        if ui.rect_contains_pointer(layout.profile_area(body)) {
                            ui.set_cursor_icon(egui::CursorIcon::Default);
                        }
                        super::reveal_focus(ui);
                    });
                ui.allocate_ui_with_layout(
                    vec2(width, 19.0),
                    egui::Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(egui::Label::new(&self.output_status).truncate());
                    },
                );
            });
        self.connect.flush_password_undo(context);
        if saved && self.connect.password.is_empty() && self.matching_password_key().is_none() {
            self.connect.revealed = None;
        }
        if (close
            || matches!(action, Some(Click::Close))
            || (self.connect.advanced.is_none()
                && !self.connect.delete
                && modal.is_top_modal
                && !modal.any_popup_open
                && context.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                })))
            && !vault_busy
        {
            if self.connect.connecting
                && let Some(worker) = &self.worker
            {
                worker.cancel();
            }
            self.connect.clear();
            self.cancel_script_connection();
            return;
        }
        if let Some((index, row_action)) = chosen {
            let profile = &self.preferences.profiles[index];
            if row_action.is_some() || self.connect.selected.as_deref() != Some(&profile.name) {
                self.connect.select(
                    profile,
                    self.preferences.settings.remember_connection_passwords
                        || self
                            .preferences
                            .profile_passwords
                            .contains_key(&profile.name),
                );
            }
            match row_action {
                Some(Click::Connect) if self.job.is_some() && !allow_busy_login => {}
                Some(click) => action = Some(click),
                None => {}
            }
        }
        match action {
            Some(Click::Connect) => self.begin_login(context, Login::Connect),
            Some(Click::Test) => self.begin_login(context, Login::Test),
            Some(Click::Save) => self.save_profile(context, false),
            Some(Click::SaveAs) => self.save_profile(context, true),
            Some(Click::New) => self
                .connect
                .new_profile(self.preferences.settings.remember_connection_passwords),
            Some(Click::Import) => self.import_profiles(),
            Some(Click::Export) => self.export_profiles(),
            Some(Click::Filters) => {
                self.connect.profiles.show_filters = !self.connect.profiles.show_filters
            }
            Some(Click::Delete) => {
                self.connect.nested_return_focus = context.memory(|memory| memory.focused());
                self.connect.delete = true;
            }
            Some(Click::Reveal) => self.reveal_password(context),
            Some(Click::CopyPassword) => {
                if let Some(password) = &self.connect.revealed {
                    context.copy_text(password.as_str().to_owned());
                    self.notice("Password copied.");
                }
            }
            Some(Click::CopySqlPlus) => self.copy_sqlplus(context),
            Some(Click::Settings) => {
                self.connect.nested_return_focus = context.memory(|memory| memory.focused());
                self.connect.revealed = None;
                let profile = &self.connect.profile;
                self.connect.advanced = Some(ConnectionSettings {
                    tns_admin: profile.tns_admin.clone(),
                    wallet: profile.wallet.clone(),
                    tcps: profile.tcps,
                    remember_passwords: self.preferences.settings.remember_connection_passwords,
                });
            }
            _ => {}
        }
        self.connection_settings(context);
        self.confirm_profile_delete(context);
        if self.connect.nested_return_focus.is_some()
            && self.connect.advanced.is_none()
            && !self.connect.delete
        {
            context.request_repaint();
        }
    }

    fn selected_password_key(&self) -> Option<&str> {
        self.connect
            .selected
            .as_deref()
            .and_then(|tag| self.preferences.profile_passwords.get(tag))
            .map(String::as_str)
    }

    fn saved_login_matches(&self, profile: &Profile) -> bool {
        self.preferences.profiles.iter().any(|stored| {
            self.connect.selected.as_ref() == Some(&stored.name) && same_login(stored, profile)
        })
    }

    fn matching_password_key(&self) -> Option<&str> {
        let profile = self.connect.candidate()?;
        self.selected_password_key()
            .filter(|_| self.saved_login_matches(&profile))
    }

    fn copy_sqlplus(&mut self, context: &Context) {
        let Some(profile) = self.connect.candidate() else {
            return;
        };
        let password =
            self.connect.revealed.as_ref().filter(|_| {
                !self.connect.password.is_empty() || self.saved_login_matches(&profile)
            });
        match profile.sqlplus_connect(password.map(|value| value.as_str())) {
            Ok((command, with_password)) => {
                context.copy_text(command);
                self.notice(if with_password {
                    "SQL*Plus command copied with the visible password."
                } else {
                    "SQL*Plus command copied. Enter the password when prompted."
                });
            }
            Err(error) => self.notice(error.to_string()),
        }
    }

    fn begin_login(&mut self, context: &Context, login: Login) {
        let Some(mut profile) = self.connect.candidate() else {
            return;
        };
        self.connect.revealed = None;
        self.connect.save_after_login = matches!(login, Login::Connect)
            && self.connect.remember
            && !self.connect.password.is_empty()
            && self.script_connect_line.is_none();
        if self.connect.save_after_login && profile.name.is_empty() {
            profile.name = format!("{}@{}", profile.username, profile.database);
            self.connect.profile.name.clone_from(&profile.name);
        }
        if self.connect.password.is_empty()
            && let Some(key) = self.selected_password_key()
        {
            if !self.saved_login_matches(&profile) {
                self.notice("Enter a password for the modified connection.");
                return;
            }
            let key = key.to_owned();
            self.vault_request(context, move || {
                VaultCompletion::Login(login, profile, read_password(&key))
            });
        } else {
            let password = self.connect.password.clone();
            self.submit_login(login, Credentials { profile, password });
        }
    }

    fn submit_login(&mut self, login: Login, credentials: Credentials) {
        match login {
            Login::Connect
                if self.connect.reconnecting_profile
                    && (self.job.is_some() || self.session.pending_transaction) =>
            {
                self.pending_credentials = Some(credentials);
                self.confirm = Some(Confirm::RecoverConnection);
            }
            Login::Connect if self.session.pending_transaction => {
                self.pending_credentials = Some(credentials);
                self.confirm = Some(Confirm::ReplaceConnection);
            }
            Login::Connect => self.connect_to(credentials),
            Login::Test => {
                self.submit(
                    Task::TestConnection {
                        credentials,
                        timeout: self.preferences.settings.timeout_seconds,
                        connect_timeout: self.preferences.settings.connect_timeout_seconds,
                    },
                    "Testing connection",
                );
            }
        }
    }

    fn reveal_password(&mut self, context: &Context) {
        if self.connect.revealed.take().is_some() {
            return;
        }
        if !self.connect.password.is_empty() {
            self.connect.revealed = Some(self.connect.password.clone());
            return;
        }
        if let Some(key) = self.matching_password_key().map(str::to_owned) {
            self.vault_request(context, move || {
                let result = read_password(&key);
                VaultCompletion::Reveal(key, result)
            });
        }
    }

    fn save_profile(&mut self, context: &Context, copy: bool) {
        let Some(profile) = self
            .connect
            .candidate()
            .filter(|profile| !profile.name.is_empty())
        else {
            return;
        };
        let original = if copy {
            None
        } else {
            self.connect.selected.clone()
        };
        if self
            .preferences
            .profiles
            .iter()
            .any(|stored| stored.name == profile.name && original.as_ref() != Some(&stored.name))
        {
            self.notice("Choose a unique tag, or select the existing connection to update it.");
            return;
        }
        let old_key = original
            .as_ref()
            .and_then(|tag| self.preferences.profile_passwords.get(tag))
            .cloned();
        if old_key.is_some()
            && self.connect.remember
            && self.connect.password.is_empty()
            && !self.saved_login_matches(&profile)
        {
            self.notice("Enter a password for the modified connection, or turn off Save password.");
            return;
        }
        let mut edit = ProfileEdit {
            original,
            profile: Some(profile),
            password_key: None,
            after_login: self.connect.save_after_login,
        };
        if self.connect.password.is_empty() || !self.connect.remember {
            edit.password_key = old_key.filter(|_| self.connect.remember);
            self.commit_profile_edit(context, edit, false);
        } else if self.storage.is_some() {
            let key = uuid::Uuid::new_v4().to_string();
            edit.password_key = Some(key.clone());
            let password = self.connect.password.clone();
            self.vault_request(context, move || {
                let result = password_entry(&key).and_then(|entry| entry.set_password(&password));
                VaultCompletion::Save(Box::new(edit), result)
            });
        } else {
            self.notice("The SQLTools settings folder is unavailable.");
        }
    }

    fn commit_profile_edit(&mut self, context: &Context, edit: ProfileEdit, new_password: bool) {
        let profiles_before = self.preferences.profiles.clone();
        let keys_before = self.preferences.profile_passwords.clone();
        let activity_before = self.preferences.profile_activity.clone();
        let activity = edit
            .original
            .as_ref()
            .and_then(|tag| self.preferences.profile_activity.remove(tag));
        let retired = edit.original.as_ref().and_then(|tag| {
            self.preferences
                .profiles
                .retain(|profile| profile.name != *tag);
            self.preferences.profile_passwords.remove(tag)
        });
        if let Some(profile) = &edit.profile {
            if let Some(activity) = activity {
                self.preferences
                    .profile_activity
                    .insert(profile.name.clone(), activity);
            }
            if let Some(key) = &edit.password_key {
                self.preferences
                    .profile_passwords
                    .insert(profile.name.clone(), key.clone());
            }
            self.preferences.profiles.push(profile.clone());
            self.preferences
                .profiles
                .sort_by(|left, right| left.name.cmp(&right.name));
        }
        if let Err(error) = self.write_preferences() {
            self.preferences.profiles = profiles_before;
            self.preferences.profile_passwords = keys_before;
            self.preferences.profile_activity = activity_before;
            self.notice(format!("Could not save the connection profile. {error}"));
            if new_password {
                self.remove_password(context, edit.password_key);
            }
            return;
        }
        if edit
            .original
            .as_ref()
            .is_some_and(|tag| self.connect.connected_profile.as_ref() == Some(tag))
        {
            self.connect.connected_profile =
                edit.profile.as_ref().map(|profile| profile.name.clone());
            if !edit.after_login {
                self.connect
                    .reconnect_profile
                    .clone_from(&self.connect.connected_profile);
            }
        }
        if let Some(profile) = edit.profile {
            self.connect.select(&profile, self.connect.remember);
            self.notice(if edit.original.is_some() {
                "Connection profile updated."
            } else {
                "Connection profile saved."
            });
        } else {
            self.connect
                .new_profile(self.preferences.settings.remember_connection_passwords);
            self.notice("Connection profile deleted.");
        }
        if retired != edit.password_key {
            self.remove_password(context, retired);
        }
    }

    fn remove_password(&mut self, context: &Context, key: Option<String>) {
        if let Some(key) = key {
            self.vault_request(context, move || {
                let result = match password_entry(&key).and_then(|entry| entry.delete_credential())
                {
                    Err(keyring::Error::NoEntry) => Ok(()),
                    other => other,
                };
                VaultCompletion::Cleanup(result)
            });
        }
    }

    fn vault_request(
        &mut self,
        context: &Context,
        operation: impl FnOnce() -> VaultCompletion + Send + 'static,
    ) {
        if self.connect.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let context = context.clone();
        let worker = thread::Builder::new()
            .name("sqltools-credentials".into())
            .spawn(move || {
                let _ = tx.send(operation());
                context.request_repaint();
            });
        if worker.is_ok() {
            self.connect.pending = Some(rx);
        } else {
            self.notice("Could not start the credential store worker.");
        }
    }

    fn connection_settings(&mut self, context: &Context) {
        let Some(settings) = &mut self.connect.advanced else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let id = egui::Id::unique("oracle-connect-settings");
        let opening =
            context.memory(|memory| memory.top_modal_layer().is_none_or(|layer| layer.id != id));
        let modal = egui::Modal::new(id).show(context, |ui| {
            let width = (context.content_rect().width() - 30.0).clamp(250.0, 414.0);
            let (body, _) = ui.allocate_exact_size(vec2(width, 278.0), egui::Sense::hover());
            let rect = |x, y, w, h| Rect::from_min_size(body.min + vec2(x, y), vec2(w, h));
            ui.put(
                rect(4.0, 0.0, width - 8.0, 22.0),
                egui::Label::new(egui::RichText::new("Connect Settings").strong()),
            );
            let network = rect(8.0, 34.0, width - 16.0, 117.0);
            ui.painter().rect_stroke(
                network,
                0.0,
                ui.visuals().window_stroke,
                egui::StrokeKind::Inside,
            );
            ui.put(
                rect(20.0, 38.0, width - 42.0, 19.0),
                egui::Label::new("Oracle Network"),
            );
            let field_width = width - 130.0;
            let tns_admin = text_field(
                ui,
                rect(110.0, 62.0, field_width, 21.0),
                "TNS_ADMIN:",
                &mut settings.tns_admin,
                true,
            );
            if opening {
                tns_admin.request_focus();
            }
            text_field(
                ui,
                rect(110.0, 90.0, field_width, 21.0),
                "Wallet:",
                &mut settings.wallet,
                true,
            );
            ui.put(
                rect(110.0, 117.0, field_width, 21.0),
                egui::Checkbox::new(&mut settings.tcps, "Use TCPS"),
            );
            ui.put(
                rect(14.0, 168.0, width - 28.0, 21.0),
                egui::Checkbox::new(
                    &mut settings.remember_passwords,
                    "Save passwords by default",
                ),
            );
            ui.put(
                rect(14.0, 201.0, width - 28.0, 29.0),
                egui::Label::new("Saved passwords are stored in the system credential store.")
                    .wrap(),
            );
            save = ui
                .put(
                    rect(width / 2.0 - 79.0, 245.0, 73.0, 23.0),
                    egui::Button::new("OK"),
                )
                .clicked();
            cancel = ui
                .put(
                    rect(width / 2.0 + 6.0, 245.0, 73.0, 23.0),
                    egui::Button::new("Cancel"),
                )
                .clicked();
        });
        if save && let Some(settings) = self.connect.advanced.take() {
            self.connect.profile.tns_admin = settings.tns_admin;
            self.connect.profile.wallet = settings.wallet;
            self.connect.profile.tcps = settings.tcps;
            if self.preferences.settings.remember_connection_passwords
                != settings.remember_passwords
                && self.selected_password_key().is_none()
            {
                self.connect.remember = settings.remember_passwords;
            }
            self.preferences.settings.remember_connection_passwords = settings.remember_passwords;
            self.persist_preferences();
        } else if cancel || modal.should_close() {
            self.connect.advanced = None;
        }
    }

    fn confirm_profile_delete(&mut self, context: &Context) {
        if !self.connect.delete {
            return;
        }
        let Some(tag) = self.connect.selected.clone() else {
            self.connect.delete = false;
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let id = egui::Id::unique("oracle-delete-profile");
        let opening =
            context.memory(|memory| memory.top_modal_layer().is_none_or(|layer| layer.id != id));
        let modal = egui::Modal::new(id).show(context, |ui| {
            ui.heading("Delete Connection");
            ui.label(format!("Delete the saved connection {tag}?"));
            ui.horizontal(|ui| {
                confirm = ui.button("Delete").clicked();
                let button = ui.button("Cancel");
                if opening {
                    button.request_focus();
                }
                cancel = button.clicked();
            });
        });
        if confirm {
            self.connect.delete = false;
            self.commit_profile_edit(
                context,
                ProfileEdit {
                    original: Some(tag),
                    profile: None,
                    password_key: None,
                    after_login: false,
                },
                false,
            );
        } else if cancel || modal.should_close() {
            self.connect.delete = false;
        }
    }
}

fn password_entry(key: &str) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(PASSWORD_SERVICE, key)
}

fn read_password(key: &str) -> keyring::Result<Zeroizing<String>> {
    password_entry(key)?.get_password().map(Zeroizing::new)
}

fn vault_message(error: &keyring::Error) -> &'static str {
    match error {
        keyring::Error::NoEntry => {
            "The saved password is missing. Enter it again and update the profile."
        }
        keyring::Error::NoStorageAccess(_) => {
            "The system credential store is locked or inaccessible."
        }
        _ => "The system credential store could not complete the request.",
    }
}

fn same_login(stored: &Profile, draft: &Profile) -> bool {
    stored.username == draft.username
        && stored.target == draft.target
        && stored.database == draft.database
        && stored.role == draft.role
        && stored.tns_admin == draft.tns_admin
        && stored.wallet == draft.wallet
        && (stored.target == Target::Tns
            || (stored.host == draft.host
                && stored.port == draft.port
                && stored.tcps == draft.tcps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::dialogs::focus_tests::frame;
    use egui::pos2;

    #[test]
    fn clicking_profile_text_or_empty_cell_selects_the_profile() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let long_tag = "Long reporting connection profile";
        app.preferences.profiles = [(long_tag, "reader"), ("Second", "writer")]
            .map(|(name, username)| Profile {
                name: name.into(),
                username: username.into(),
                ..Default::default()
            })
            .into();
        app.open_connection_dialog();
        app.connect.profile.username = "draft user".into();

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1060.0, 720.0));
        let render = |app: &mut App, events| {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    // A widget painted earlier can already have requested a text cursor.
                    ui.set_cursor_icon(egui::CursorIcon::Text);
                    app.desktop(ui);
                },
            );
            output.textures_delta.clear();
            output
        };
        render(&mut app, Vec::new());
        let initial = render(&mut app, Vec::new());
        let label_center = |label| {
            initial
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing Connect label {label}"))
        };
        let empty_cell = pos2(label_center("Last usage").x, label_center("Second").y);
        let hover =
            |app: &mut App, position| render(app, vec![egui::Event::PointerMoved(position)]);
        let field = hover(&mut app, label_center("draft user"));
        assert_eq!(field.platform_output.cursor_icon, egui::CursorIcon::Text);
        let row = hover(&mut app, label_center(long_tag));
        assert_eq!(row.platform_output.cursor_icon, egui::CursorIcon::Default);
        assert!(row.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.text() == long_tag && text.galley.elided)
        }));

        let click = |app: &mut App, position| {
            let pointer = |pressed| egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let hover = hover(app, position);
            render(app, vec![pointer(true)]);
            render(app, vec![pointer(false)]);
            hover
        };
        for (position, name, username) in [
            (label_center(long_tag), long_tag, "reader"),
            (empty_cell, "Second", "writer"),
        ] {
            let hover = click(&mut app, position);
            assert_eq!(app.connect.selected.as_deref(), Some(name));
            assert_eq!(app.connect.profile.username, username);
            assert!(app.connect.remember);
            assert_eq!(hover.platform_output.cursor_icon, egui::CursorIcon::Default);
            assert!(app.job.is_none());
        }

        app.connect.profile.username = "edited user".into();
        click(&mut app, label_center("Second"));
        assert_eq!(app.connect.profile.username, "edited user");
    }

    #[test]
    fn connection_keyboard_navigation_selects_profiles_and_does_not_submit_from_a_checkbox() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.preferences.profiles = ["First", "Second"]
            .map(|name| Profile {
                name: name.into(),
                username: "test-user".into(),
                ..Default::default()
            })
            .into();
        frame(&mut app, &context, None);
        app.document().focus_editor(&context);
        frame(&mut app, &context, None);
        app.open_connection_dialog();
        frame(&mut app, &context, None);
        frame(&mut app, &context, None);

        let press = |app: &mut App, key| frame(app, &context, Some((key, egui::Modifiers::NONE)));
        press(&mut app, egui::Key::Tab);
        frame(&mut app, &context, None);
        let table = context.memory(|memory| memory.focused()).unwrap();
        assert!(context.read_response(table).unwrap().rect.height() > 200.0);
        press(&mut app, egui::Key::End);
        assert_eq!(app.connect.selected.as_deref(), Some("Second"));
        assert_eq!(context.memory(|memory| memory.focused()), Some(table));

        let reach = |app: &mut App, title: &str| {
            for _ in 0..64 {
                let output = press(app, egui::Key::Tab);
                let Some(focused) = context.memory(|memory| memory.focused()) else {
                    continue;
                };
                let response = context.read_response(focused).unwrap();
                if output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::epaint::Shape::Text(text)
                        if text.galley.text() == title
                            && response.rect.contains(text.visual_bounding_rect().center()))
                }) {
                    return focused;
                }
            }
            panic!("{title} was unreachable by Tab");
        };
        reach(&mut app, "Read Only");
        press(&mut app, egui::Key::Enter);
        assert!(app.connect.profile.read_only);
        assert!(app.job.is_none());
        assert!(app.connect.open);

        reach(&mut app, "Autocommit");
        press(&mut app, egui::Key::Space);
        assert!(app.connect.candidate().unwrap().autocommit);
        assert!(!app.session.autocommit && app.job.is_none());

        let copied = |frame: egui::FullOutput| {
            frame
                .platform_output
                .commands
                .into_iter()
                .find_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                })
        };
        let secret = "example @/ pass";
        app.connect.password = Zeroizing::new(secret.into());
        reach(&mut app, "Copy SQL*Plus");
        let command = copied(press(&mut app, egui::Key::Enter)).unwrap();
        assert_eq!(
            command,
            r#"CONNECT "test-user"@"//localhost:1521/FREEPDB1""#
        );
        reach(&mut app, "Show");
        assert!(copied(press(&mut app, egui::Key::Enter)).is_none());
        reach(&mut app, "Copy password");
        assert_eq!(
            copied(press(&mut app, egui::Key::Enter)).as_deref(),
            Some(secret)
        );
        reach(&mut app, "Copy SQL*Plus");
        let command = copied(press(&mut app, egui::Key::Enter)).unwrap();
        assert_eq!(
            command,
            r#"CONNECT "test-user"/"example @/ pass"@"//localhost:1521/FREEPDB1""#
        );
        // A saved password belongs to the original destination even while it is visible.
        app.preferences
            .profile_passwords
            .insert("Second".into(), "fixture-key".into());
        app.connect.password.zeroize();
        app.connect.profile.host = "another-host".into();
        let command = copied(press(&mut app, egui::Key::Enter)).unwrap();
        assert_eq!(
            command,
            r#"CONNECT "test-user"@"//another-host:1521/FREEPDB1""#
        );
        assert!(!app.output_status.contains(secret));

        let settings = reach(&mut app, "Settings…");
        press(&mut app, egui::Key::Enter);
        frame(&mut app, &context, None);
        let advanced = egui::Id::unique("oracle-connect-settings");
        for _ in 0..9 {
            press(&mut app, egui::Key::Tab);
            frame(&mut app, &context, None);
            if let Some(id) = context.memory(|memory| memory.focused()) {
                assert_eq!(context.read_response(id).unwrap().layer_id.id, advanced);
            }
        }
        press(&mut app, egui::Key::Escape);
        frame(&mut app, &context, None);
        frame(&mut app, &context, None);
        assert!(app.connect.advanced.is_none());
        assert_eq!(context.memory(|memory| memory.focused()), Some(settings));
    }

    #[test]
    fn original_button_rows_stay_aligned_at_minimum_and_wide_viewport_sizes() {
        for width in [620.0, 740.0, 1060.0, 1600.0] {
            let layout = DialogLayout::new(width);
            let body = Rect::from_min_size(pos2(0.0, 0.0), vec2(layout.width, layout.height));
            let list = layout.rect(body, 7.0, 6.0, 306.0, 217.0);
            let actions = [210.0, 226.0]
                .map(|y| [322.0, 375.0, 428.0].map(|x| layout.rect(body, x, y, 50.0, 14.0)));
            assert!(list.right() < actions[0][0].left());
            for row in actions {
                assert!(row.into_iter().all(|rect| body.contains_rect(rect)));
            }
            assert!(actions[0][2].bottom() < actions[1][2].top());
            assert_eq!(actions[0][1].left(), actions[1][1].left());
        }
    }

    #[test]
    fn controls_are_painted_inside_the_dialog_in_tns_and_direct_modes() {
        use egui::epaint::Shape;
        fn label_position(shapes: &[egui::epaint::ClippedShape], label: &str) -> Rect {
            let (clip, text) = shapes
                .iter()
                .rev()
                .find_map(|shape| {
                    if let Shape::Text(text) = &shape.shape
                        && text.galley.text() == label
                    {
                        return Some((shape.clip_rect, text));
                    }
                    None
                })
                .unwrap_or_else(|| panic!("missing Connect control {label}"));
            let rect = text.visual_bounding_rect();
            assert!(
                clip.expand(1.0).contains_rect(rect),
                "clipped Connect control {label}: {rect:?} in {clip:?}"
            );
            rect
        }
        for (width, height) in [(740.0, 470.0), (1060.0, 720.0)] {
            let context = Context::default();
            let mut app = App::initialize(&context, None, Vec::new());
            app.preferences.profiles.push(Profile {
                name: "Reporting".into(),
                username: "report_reader".into(),
                ..Default::default()
            });
            app.open_connection_dialog();
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height));
            let paint = |app: &mut App| {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| app.desktop(ui),
                );
                output.textures_delta.clear();
                output.shapes
            };
            let buttons = ["Connect", "Save", "Close", "Test", "Delete", "Settings…"];
            let _ = paint(&mut app);
            let _ = paint(&mut app);
            let direct = paint(&mut app);
            let copy_password = label_position(&direct, "Copy password");
            let copy_sqlplus = label_position(&direct, "Copy SQL*Plus");
            assert!(copy_password.right() < copy_sqlplus.left());
            assert!(label_position(&direct, "Password:").bottom() < copy_password.top());
            assert!(copy_sqlplus.bottom() < label_position(&direct, "Connect by:").top());
            label_position(&direct, "Host:");
            label_position(&direct, "Service:");
            for label in ["report_reader", "FREEPDB1 @ localhost"] {
                assert!(
                    direct.iter().any(|shape| {
                        matches!(&shape.shape, Shape::Text(text)
                        if text.galley.text() == label && !text.galley.elided)
                    }),
                    "{label} must fit in the saved connections table at {width} px"
                );
            }
            let options = ["Read Only", "Autocommit", "Save password"]
                .map(|label| label_position(&direct, label));
            assert!(options.windows(2).all(|pair| {
                (pair[0].left() - pair[1].left()).abs() < 2.0 && pair[0].bottom() < pair[1].top()
            }));
            let expected = buttons.map(|label| label_position(&direct, label));
            assert!(expected[0].bottom() < expected[3].top());
            for (left, right) in [(0, 1), (1, 2), (3, 4), (4, 5)] {
                assert!(expected[left].right() < expected[right].left());
            }
            let profile_actions = ["New", "Import…", "Save As…", "Export…"]
                .map(|label| label_position(&direct, label));
            assert!(
                profile_actions
                    .windows(2)
                    .all(|pair| pair[0].right() < pair[1].left())
            );
            app.connect.profile.target = Target::Tns;
            let tns = paint(&mut app);
            label_position(&tns, "TNS alias:");
            assert!(!tns.iter().any(
                |shape| matches!(&shape.shape, Shape::Text(text) if text.galley.text() == "Host:")
            ));
            for (index, label) in buttons.into_iter().enumerate() {
                let actual = label_position(&tns, label);
                assert!(
                    expected[index].center().distance(actual.center()) <= 1.0,
                    "{width}×{height} {label} moved from {:?} to {:?}",
                    expected[index],
                    actual,
                );
            }
            app.connect.advanced = Some(ConnectionSettings {
                tns_admin: String::new(),
                wallet: String::new(),
                tcps: false,
                remember_passwords: false,
            });
            let _ = paint(&mut app);
            let settings = paint(&mut app);
            assert!(
                label_position(&settings, "OK").right()
                    < label_position(&settings, "Cancel").left()
            );
        }
    }

    #[test]
    fn recent_connection_defaults_to_saving_passwords_and_respects_an_explicit_opt_out() {
        let context = Context::default();
        for (settings, remember) in [
            (serde_json::json!({}), true),
            (
                serde_json::json!({ "remember_connection_passwords": false }),
                false,
            ),
        ] {
            let storage = tempfile::tempdir().unwrap();
            let preferences = serde_json::json!({
                "settings": settings,
                "profiles": [{ "name": "Recent", "username": "demo" }],
                "profile_activity": { "Recent": { "last_used": "2026-01-01 12:00" } },
            });
            std::fs::write(
                storage.path().join("preferences.json"),
                preferences.to_string(),
            )
            .unwrap();
            let load = || App::initialize(&context, Some(storage.path().into()), Vec::new());
            let mut app = load();
            app.open_connection_dialog();
            assert_eq!(app.connect.selected.as_deref(), Some("Recent"));
            assert_eq!(app.connect.remember, remember);
            app.connect.profile.name = "Renamed".into();
            app.save_profile(&context, false);
            assert_eq!(load().preferences.profiles[0].name, "Renamed");
            assert_eq!(app.connect.remember, remember);
            assert!(app.selected_password_key().is_none());
        }
    }

    #[test]
    fn incomplete_port_and_modified_login_do_not_use_the_saved_password() {
        let mut dialog = ConnectDialog::default();
        let profile = Profile {
            username: "user".into(),
            ..Profile::default()
        };
        dialog.select(&profile, true);
        assert!(same_login(&profile, &dialog.candidate().unwrap()));
        dialog.port.clear();
        assert!(dialog.candidate().is_none());
        dialog.port = "1521".into();
        dialog.profile.host = "changed".into();
        assert!(!same_login(&profile, &dialog.candidate().unwrap()));
    }

    #[test]
    fn saving_autocommit_preserves_other_profiles_and_the_active_session() {
        let context = Context::default();
        let storage = tempfile::tempdir().unwrap();
        std::fs::write(
            storage.path().join("preferences.json"),
            r#"{"profiles":[{"name":"One","username":"demo"},{"name":"Two","username":"demo"}]}"#,
        )
        .unwrap();
        let load = || App::initialize(&context, Some(storage.path().into()), Vec::new());
        let mut app = load();
        assert!(app.preferences.profiles.iter().all(|p| !p.autocommit));
        assert!(!Profile::default().autocommit);
        app.connect.select(&app.preferences.profiles[0], false);
        app.connect.profile.autocommit = true;
        app.save_profile(&context, false);
        assert!(!app.session.autocommit);
        let mut app = load();
        assert!(app.preferences.profiles[0].autocommit);
        assert!(!app.preferences.profiles[1].autocommit);
        app.connect.select(&app.preferences.profiles[0], false);
        app.connect.profile.autocommit = false;
        app.save_profile(&context, false);
        assert!(!load().preferences.profiles[0].autocommit);
    }

    #[test]
    fn status_bar_shows_autocommit_only_for_the_active_session() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let indicator = |app: &App| {
            let mut frame = context.run_ui(egui::RawInput::default(), |ui| app.status(ui));
            frame.textures_delta.clear();
            frame.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::epaint::Shape::Text(text)
                    if text.galley.text() == "Autocommit ON")
            })
        };
        app.connect.profile.autocommit = true;
        assert!(!indicator(&app));
        app.session.connection = Some("Fixture".into());
        assert!(!indicator(&app));
        app.session.autocommit = true;
        assert!(indicator(&app));
        app.session = Default::default();
        assert!(!indicator(&app));
    }

    #[test]
    fn updating_a_saved_connection_preserves_its_password_reference_and_hides_the_secret() {
        let context = Context::default();
        let storage = tempfile::tempdir().unwrap();
        let mut app = App::initialize(&context, Some(storage.path().into()), Vec::new());
        let profile = Profile {
            name: "Test profile".into(),
            username: "test-user".into(),
            ..Profile::default()
        };
        app.preferences.profiles.push(profile.clone());
        app.preferences
            .profile_passwords
            .insert(profile.name.clone(), "test-vault-id".into());
        app.connect.select(&profile, true);
        app.connection_started(profile.name.clone());
        app.connection_succeeded(&context);
        app.open_connection_dialog();
        let (tx, rx) = mpsc::channel();
        app.connect.pending = Some(rx);
        let secret = "only in the credential store";
        tx.send(VaultCompletion::Reveal(
            "test-vault-id".into(),
            Ok(Zeroizing::new(secret.into())),
        ))
        .ok()
        .unwrap();
        app.collect_connection_password(&context);
        assert!(
            app.connect
                .revealed
                .as_ref()
                .is_some_and(|value| value.as_str() == secret)
        );
        app.reveal_password(&context);
        assert!(app.connect.revealed.is_none());

        app.connect.profile.name = "Renamed profile".into();
        app.save_profile(&context, false);
        assert_eq!(app.preferences.profiles.len(), 1);
        assert_eq!(app.preferences.profiles[0].name, "Renamed profile");
        assert_eq!(app.selected_password_key(), Some("test-vault-id"));
        assert_eq!(
            app.connect.reconnect_profile.as_deref(),
            Some("Renamed profile")
        );
        assert!(
            !app.preferences
                .profile_passwords
                .contains_key("Test profile")
        );
        let preferences = std::fs::read_to_string(storage.path().join("preferences.json")).unwrap();
        assert!(!preferences.contains(secret));
        assert!(preferences.contains("test-vault-id"));
    }

    #[test]
    fn reconnect_with_a_pending_transaction_confirms_the_edited_service() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.session.can_reconnect = true;
        app.session.pending_transaction = true;
        let profile = Profile {
            name: "Fixture".into(),
            username: "demo".into(),
            database: "UPDATED".into(),
            ..Profile::default()
        };
        app.connect.reconnect_profile = Some(profile.name.clone());
        app.preferences.profiles.push(profile);
        app.action(crate::ui::Action::Reconnect, &context);
        assert!(app.connect.open && app.confirm.is_none());
        app.connect.password = Zeroizing::new("fixture".into());
        app.begin_login(&context, Login::Connect);
        assert!(matches!(app.confirm, Some(Confirm::RecoverConnection)));
        assert_eq!(
            app.pending_credentials.as_ref().unwrap().profile.database,
            "UPDATED"
        );
    }

    #[test]
    fn changing_a_saved_destination_requires_a_new_password_before_update_or_reveal() {
        let context = Context::default();
        let storage = tempfile::tempdir().unwrap();
        let mut app = App::initialize(&context, Some(storage.path().into()), Vec::new());
        let profile = Profile {
            name: "Stored profile".into(),
            username: "test-user".into(),
            ..Profile::default()
        };
        app.preferences.profiles.push(profile.clone());
        app.preferences
            .profile_passwords
            .insert(profile.name.clone(), "fixture-key".into());
        app.connect.select(&profile, true);
        app.connect.profile.autocommit = true;
        assert_eq!(app.matching_password_key(), Some("fixture-key"));
        app.connect.direct_database = "OTHER".into();
        assert!(app.matching_password_key().is_none());
        app.reveal_password(&context);
        app.save_profile(&context, false);
        assert!(!app.connect.waiting_for_vault());
        assert!(app.output_status.contains("Enter a password"));
        assert_eq!(app.preferences.profiles[0].database, profile.database);
        assert_eq!(app.selected_password_key(), Some("fixture-key"));
        app.connect.select(&profile, true);
        app.connect.profile.username = "another-user".into();
        app.save_profile(&context, false);
        assert_eq!(app.preferences.profiles[0].username, profile.username);
    }

    #[test]
    fn failed_login_does_not_replace_a_saved_password() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        let profile = Profile {
            name: "Existing connection".into(),
            username: "test-user".into(),
            ..Profile::default()
        };
        app.preferences.profiles.push(profile.clone());
        app.preferences
            .profile_passwords
            .insert(profile.name.clone(), "original-key".into());
        app.connect.select(&profile, true);
        app.connect.save_after_login = true;
        app.connection_started(profile.name);
        app.connection_failed();
        assert!(!app.connect.save_after_login);
        assert!(!app.connect.waiting_for_vault());
        assert_eq!(app.selected_password_key(), Some("original-key"));
    }

    #[test]
    #[ignore = "requires an unlocked system credential store"]
    fn platform_credential_store_round_trips_and_deletes_a_disposable_password() {
        let key = uuid::Uuid::new_v4().to_string();
        let password = Zeroizing::new(uuid::Uuid::new_v4().to_string());
        let entry = password_entry(&key).unwrap();
        entry.set_password(&password).unwrap();
        let stored = read_password(&key);
        let deleted = entry.delete_credential();
        assert!(stored.is_ok_and(|stored| *stored == *password));
        assert!(deleted.is_ok());
        assert!(matches!(read_password(&key), Err(keyring::Error::NoEntry)));
    }

    #[test]
    #[ignore = "requires an unlocked system credential store"]
    fn saved_profile_reloads_and_reveals_a_password_without_writing_it_to_preferences() {
        use std::time::{Duration, Instant};

        struct TemporaryPassword(keyring::Entry);
        impl Drop for TemporaryPassword {
            fn drop(&mut self) {
                let _ = self.0.delete_credential();
            }
        }

        let context = Context::default();
        let storage = tempfile::tempdir().unwrap();
        let mut app = App::initialize(&context, Some(storage.path().into()), Vec::new());
        app.open_connection_dialog();
        app.connect.profile.name = "Credential store test".into();
        app.connect.profile.username = "worksheet-test".into();
        assert!(app.connect.remember);
        let password = Zeroizing::new(uuid::Uuid::new_v4().to_string());
        app.connect.password = password.clone();
        let wait = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while app.connect.waiting_for_vault() {
                assert!(
                    Instant::now() < deadline,
                    "credential-store task did not finish"
                );
                thread::sleep(Duration::from_millis(2));
                app.collect_connection_password(&context);
            }
        };
        app.save_profile(&context, false);
        wait(&mut app);
        let key = app.selected_password_key().unwrap().to_owned();
        let temporary = TemporaryPassword(password_entry(&key).unwrap());
        let saved = std::fs::read_to_string(storage.path().join("preferences.json")).unwrap();
        assert!(!saved.contains(password.as_str()));
        drop(app);

        let mut app = App::initialize(&context, Some(storage.path().into()), Vec::new());
        let profile = app.preferences.profiles[0].clone();
        app.connect.select(&profile, true);
        app.connect.open = true;
        app.reveal_password(&context);
        wait(&mut app);
        assert!(
            app.connect
                .revealed
                .as_ref()
                .is_some_and(|result| **result == *password)
        );
        app.connect.direct_database = "SECOND".into();
        app.save_profile(&context, false);
        assert_eq!(app.preferences.profiles[0].database, profile.database);
        let replacement = Zeroizing::new(uuid::Uuid::new_v4().to_string());
        app.connect.password = replacement.clone();
        app.save_profile(&context, false);
        wait(&mut app);
        let new_key = app.matching_password_key().unwrap().to_owned();
        let _replacement_entry = TemporaryPassword(password_entry(&new_key).unwrap());
        assert_ne!(key, new_key);
        assert!(read_password(&new_key).is_ok_and(|stored| *stored == *replacement));
        assert!(matches!(read_password(&key), Err(keyring::Error::NoEntry)));
        app.connect.direct_database = "THIRD".into();
        app.connect.remember = false;
        app.save_profile(&context, false);
        wait(&mut app);
        assert_eq!(app.preferences.profiles[0].database, "THIRD");
        assert!(app.selected_password_key().is_none());
        assert!(matches!(
            read_password(&new_key),
            Err(keyring::Error::NoEntry)
        ));
        app.connect.clear();
        assert!(app.connect.revealed.is_none());
        drop(temporary);
        assert!(matches!(read_password(&key), Err(keyring::Error::NoEntry)));
    }
}
