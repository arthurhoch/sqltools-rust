use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use eframe::egui::{self, Context, ViewportCommand};
use rfd::FileDialog;

use crate::workspace::{self, Worksheet, Workspace};

use super::{App, Confirm};

const WORKSPACE_SUFFIX: &str = "sqltools-workspace";

fn sql_dialog() -> FileDialog {
    FileDialog::new()
        .add_filter(
            "Oracle scripts",
            &["sql", "pls", "pks", "pkb", "prc", "fnc", "trg", "vw", "ddl"],
        )
        .add_filter("All files", &["*"])
}

fn workspace_dialog() -> FileDialog {
    FileDialog::new().add_filter("SQLTools workspace", &[WORKSPACE_SUFFIX])
}

fn remember(paths: &mut Vec<PathBuf>, path: PathBuf) {
    paths.retain(|existing| existing != &path);
    paths.insert(0, path);
    paths.truncate(15);
}

impl App {
    pub(super) fn choose_open(&mut self) {
        if let Some(paths) = sql_dialog().pick_files() {
            for path in paths {
                self.open_file(path, None);
            }
        }
    }

    pub(super) fn open_file(&mut self, path: PathBuf, line: Option<usize>) {
        if crate::legacy::workspace_extension(&path) {
            match Workspace::load(&path) {
                Ok(workspace) => self.append_snapshot(workspace),
                Err(error) => self.notice(format!("Could not open workspace: {error}")),
            }
            return;
        }
        let path = path.canonicalize().unwrap_or(path);
        if let Some(existing) = self
            .documents
            .iter()
            .position(|doc| doc.sheet.path.as_ref() == Some(&path))
        {
            self.active = existing;
        } else {
            match Worksheet::open(path.clone()) {
                Ok(sheet) => self.add_document(sheet, None),
                Err(error) => {
                    self.notice(format!("Could not open {}: {error}", path.display()));
                    return;
                }
            }
        }
        self.document_mut().editor.goto = line;
        remember(&mut self.preferences.recent, path);
        self.persist_preferences();
    }

    pub(super) fn save_file(&mut self, index: usize, choose: bool) -> bool {
        let document = &self.documents[index];
        let path = if choose || document.sheet.path.is_none() {
            let name = document.name();
            let filename = if Path::new(name).extension().is_some() {
                name.into()
            } else {
                format!("{name}.sql")
            };
            let mut dialog = sql_dialog().set_file_name(filename);
            if let Some(directory) = document.sheet.path.as_deref().and_then(Path::parent) {
                dialog = dialog.set_directory(directory);
            }
            let Some(path) = dialog.save_file() else {
                return false;
            };
            path
        } else if let Some(path) = &document.sheet.path {
            path.clone()
        } else {
            return false;
        };
        if self
            .documents
            .iter()
            .enumerate()
            .any(|(other, document)| other != index && document.sheet.path.as_ref() == Some(&path))
        {
            self.notice("That path is open in a different worksheet.");
            return false;
        }
        match self.documents[index].sheet.save(path.clone()) {
            Ok(()) => {
                remember(&mut self.preferences.recent, path);
                self.persist_preferences();
                self.dirty_snapshot = true;
                self.notice(format!("Saved {}", self.documents[index].name()));
                true
            }
            Err(error) => {
                self.notice(format!("Save failed: {error}"));
                false
            }
        }
    }

    pub(super) fn save_all(&mut self) -> bool {
        for index in 0..self.documents.len() {
            if self.documents[index].sheet.modified && !self.save_file(index, false) {
                return false;
            }
        }
        true
    }

    pub(super) fn reload(&mut self) {
        if let Some(path) = self.document().sheet.path.clone() {
            match Worksheet::open(path) {
                Ok(sheet) => {
                    self.document_mut().sheet = sheet;
                    self.dirty_snapshot = true;
                    self.notice("Reloaded from disk.");
                }
                Err(error) => self.notice(format!("Reload failed: {error}")),
            }
        }
    }

    pub(super) fn move_file(&mut self) {
        let document = self.document();
        let Some(source) = document.sheet.path.as_deref() else {
            return;
        };
        let mut dialog = sql_dialog().set_file_name(document.name());
        if let Some(parent) = source.parent() {
            dialog = dialog.set_directory(parent);
        }
        if let Some(path) = dialog.save_file() {
            match self.document_mut().sheet.move_to(path.clone()) {
                Ok(()) => {
                    remember(&mut self.preferences.recent, path);
                    self.persist_preferences();
                    self.dirty_snapshot = true;
                    self.notice("File moved.");
                }
                Err(error) => self.notice(format!("Could not move file: {error}")),
            }
        }
    }

    pub(super) fn ask_close(&mut self, index: usize) {
        if self.documents[index].sheet.modified {
            self.confirm = Some(Confirm::Close(index));
        } else {
            self.close_document(index);
        }
    }

    pub(super) fn close_document(&mut self, index: usize) {
        self.documents.remove(index);
        if self.documents.is_empty() {
            self.new_document(String::new(), None);
        } else {
            if index < self.active {
                self.active -= 1;
            }
            self.active = self.active.min(self.documents.len() - 1);
        }
        self.dirty_snapshot = true;
    }

    pub(super) fn ask_exit(&mut self, context: &Context) {
        if self.job.is_some()
            || self.session.pending_transaction
            || self.documents.iter().any(|doc| doc.sheet.modified)
        {
            self.confirm = Some(Confirm::Exit);
        } else {
            self.exit(context);
        }
    }

    pub(super) fn exit(&mut self, context: &Context) {
        self.autosave();
        self.allow_exit = true;
        context.send_viewport_cmd(ViewportCommand::Close);
    }

    fn snapshot(&self) -> Workspace {
        Workspace::new(
            self.active,
            self.documents
                .iter()
                .map(|doc| {
                    let mut sheet = doc.sheet.clone();
                    sheet.caret_line = Some(doc.editor.line_column.0);
                    sheet
                })
                .collect(),
        )
    }

    pub(super) fn restore(&mut self, workspace: Workspace) {
        self.documents.clear();
        for sheet in workspace.worksheets {
            self.add_document(sheet, None);
        }
        if self.documents.is_empty() {
            self.new_document(String::new(), None);
        }
        self.active = workspace.active.min(self.documents.len() - 1);
    }

    pub(super) fn clear_workspace(&mut self) {
        self.workspace_path = None;
        self.restore(Workspace::new(0, Vec::new()));
    }

    pub(super) fn choose_workspace(&mut self) {
        if let Some(path) = workspace_dialog()
            .add_filter(
                "SQLTools 2.0 workspace or snapshot",
                &["oe-workspace", "oe-snapshot"],
            )
            .pick_file()
        {
            self.open_workspace(path);
        }
    }

    pub(super) fn open_workspace(&mut self, path: PathBuf) {
        match Workspace::load(&path) {
            Ok(workspace) => {
                self.restore(workspace);
                self.workspace_path = path
                    .extension()
                    .is_some_and(|extension| extension == WORKSPACE_SUFFIX)
                    .then_some(path.clone());
                remember(&mut self.preferences.recent_workspaces, path);
                self.persist_preferences();
                self.notice("Workspace opened.");
            }
            Err(error) => self.notice(format!("Could not open workspace: {error}")),
        }
    }

    pub(super) fn save_workspace(&mut self, choose: bool) {
        let path = match (&self.workspace_path, choose) {
            (Some(path), false) => Some(path.clone()),
            _ => workspace_dialog()
                .set_file_name(format!("Workspace.{WORKSPACE_SUFFIX}"))
                .save_file(),
        };
        if let Some(path) = path {
            match self.snapshot().save(&path) {
                Ok(()) => {
                    self.workspace_path = Some(path.clone());
                    remember(&mut self.preferences.recent_workspaces, path);
                    self.persist_preferences();
                    self.notice("Workspace saved.");
                }
                Err(error) => self.notice(format!("Could not save workspace: {error}")),
            }
        }
    }

    pub(super) fn quick_save(&mut self) {
        let Some(path) = &self.storage else {
            self.notice("Application settings folder is unavailable.");
            return;
        };
        let result = fs::create_dir_all(path)
            .and_then(|()| self.snapshot().save(&path.join("snapshot.json")));
        match result {
            Ok(()) => self.notice("Snapshot saved."),
            Err(error) => self.notice(format!("Could not save snapshot: {error}")),
        }
    }

    pub(super) fn quick_open(&mut self) {
        let Some(path) = &self.storage else {
            self.notice("Application settings folder is unavailable.");
            return;
        };
        match Workspace::load(&path.join("snapshot.json")) {
            Ok(workspace) => self.append_snapshot(workspace),
            Err(error) => self.notice(format!("Could not open snapshot: {error}")),
        }
    }

    pub(super) fn copy_workspace(&mut self, context: &Context) {
        match serde_json::to_string(&self.snapshot()) {
            Ok(json) => {
                context.copy_text(json);
                self.notice("Workspace copied.");
            }
            Err(error) => self.notice(format!("Could not copy workspace: {error}")),
        }
    }

    pub(super) fn paste_workspace(&mut self, context: &Context) {
        self.paste_pending = true;
        context.send_viewport_cmd(ViewportCommand::RequestPaste);
    }

    pub(super) fn receive_workspace_paste(&mut self, context: &Context) {
        if !self.paste_pending {
            return;
        }
        let clipboard = context.input_mut(|input| {
            let index = input
                .events
                .iter()
                .position(|event| matches!(event, egui::Event::Paste(_)))?;
            if let egui::Event::Paste(text) = input.events.remove(index) {
                Some(text)
            } else {
                None
            }
        });
        if let Some(text) = clipboard {
            self.paste_pending = false;
            match Workspace::from_json(&text) {
                Ok(workspace) => self.append_snapshot(workspace),
                Err(error) => {
                    self.notice(format!("Clipboard does not contain a workspace: {error}"))
                }
            }
        }
    }

    fn append_snapshot(&mut self, workspace: Workspace) {
        for mut sheet in workspace.worksheets {
            if self
                .documents
                .iter()
                .any(|doc| doc.sheet.path.is_some() && doc.sheet.path == sheet.path)
            {
                sheet.path = None;
                sheet.modified = !sheet.text.is_empty();
            }
            self.add_document(sheet, None);
        }
        self.notice("Snapshot opened in new worksheets.");
    }

    pub(super) fn persist_preferences(&mut self) {
        let Some(storage) = &self.storage else {
            return;
        };
        let result = fs::create_dir_all(storage).and_then(|()| {
            let path = storage.join("preferences.json");
            if self.preferences.settings.keep_history {
                workspace::save_json(&path, &self.preferences)
            } else {
                let history = std::mem::take(&mut self.preferences.history);
                let result = workspace::save_json(&path, &self.preferences);
                self.preferences.history = history;
                result
            }
        });
        if let Err(error) = result {
            self.notice(format!("Could not save preferences: {error}"));
        }
    }

    pub(super) fn autosave(&mut self) {
        self.last_snapshot = Instant::now();
        if !self.dirty_snapshot {
            return;
        }
        self.persist_preferences();
        if self.preferences.settings.autosave
            && let Some(storage) = &self.storage
        {
            let result = fs::create_dir_all(storage)
                .and_then(|()| self.snapshot().save(&storage.join("autosave.json")));
            if let Err(error) = result {
                self.notice(format!("Autosave failed: {error}"));
                return;
            }
        }
        self.dirty_snapshot = false;
    }
}
