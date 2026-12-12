use std::{
    env, fs,
    ops::Range,
    path::{Path, PathBuf},
    time::Instant,
};

use eframe::egui::{self, Context, ViewportCommand};
use rfd::FileDialog;

use crate::workspace::{self, OpenWorkspace, Worksheet, Workspace};

use super::{App, Confirm};

const WORKSPACE_SUFFIX: &str = "oe-workspace";

fn sql_dialog() -> FileDialog {
    FileDialog::new()
        .add_filter(
            "Oracle scripts",
            &["sql", "pls", "pks", "pkb", "prc", "fnc", "trg", "vw", "ddl"],
        )
        .add_filter("All files", &["*"])
}

fn workspace_dialog() -> FileDialog {
    FileDialog::new()
        .add_filter("SQLTools workspace", &[WORKSPACE_SUFFIX])
        .add_filter("SQLTools Rust workspace", &["sqltools-workspace"])
}

fn remember(paths: &mut Vec<PathBuf>, path: PathBuf) {
    paths.retain(|existing| existing != &path);
    paths.insert(0, path);
    paths.truncate(15);
}

pub(super) fn show_file_manager(path: &Path, select: bool) -> std::io::Result<()> {
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("/usr/bin/open");
        if select {
            command.arg("-R");
        }
        command.arg(path);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("explorer.exe");
        let mut argument = std::ffi::OsString::new();
        if select {
            argument.push("/select,");
        }
        argument.push(path.as_os_str());
        command.arg(argument);
        command
    };
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = Command::new("xdg-open");
        let directory = if select {
            path.parent()
                .ok_or_else(|| std::io::Error::other("The file has no containing folder."))?
        } else {
            path
        };
        command.arg(directory);
        command
    };
    let _ = std::thread::Builder::new()
        .name("sqltools-show-location".into())
        .spawn({
            let mut viewer = command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            move || {
                let _ = viewer.wait();
            }
        })?;
    Ok(())
}

impl App {
    pub(super) fn choose_open(&mut self) {
        if let Some(paths) = sql_dialog().pick_files() {
            for path in paths {
                self.open_file(path, None);
            }
        }
    }

    pub(super) fn open_under_cursor(&mut self) {
        let document = self.document();
        let text = &document.sheet.text;
        let caret = crate::script::char_to_byte(text, document.editor.caret);
        let selection = crate::script::char_to_byte(text, document.editor.selection.start)
            ..crate::script::char_to_byte(text, document.editor.selection.end);
        let Some(reference) = file_reference(text, caret, selection) else {
            self.notice("Put the cursor on a file name or select its path.");
            return;
        };
        let current = document.sheet.path.as_deref().and_then(Path::parent);
        let open = self
            .documents
            .iter()
            .filter_map(|doc| doc.sheet.path.as_deref()?.parent());
        let workspace = self
            .workspace_file
            .as_ref()
            .and_then(|file| file.path().parent());
        let working = env::current_dir().ok();
        let search_path = env::var_os("PATH");
        let directories = current
            .into_iter()
            .map(Path::to_owned)
            .chain(working)
            .chain(workspace.into_iter().map(Path::to_owned))
            .chain(open.map(Path::to_owned))
            .chain(
                search_path
                    .as_deref()
                    .into_iter()
                    .flat_map(env::split_paths),
            );
        if let Some(path) = find_reference(Path::new(reference), directories) {
            self.open_file(path, None);
        } else {
            self.notice(format!("File not found: {reference}"));
        }
    }

    pub(super) fn reveal_file(&mut self) {
        let Some(path) = self.document().sheet.path.as_deref() else {
            return;
        };
        if let Err(error) = show_file_manager(path, true) {
            self.notice(format!("Could not show the file location. {error}"));
        }
    }

    pub(super) fn open_settings_folder(&mut self) {
        let Some(directory) = crate::workspace::config_directory() else {
            self.notice("No settings folder is available.");
            return;
        };
        if let Err(error) =
            std::fs::create_dir_all(&directory).and_then(|()| show_file_manager(&directory, false))
        {
            self.notice(format!("Could not open the settings folder. {error}"));
        }
    }

    pub(super) fn open_file(&mut self, path: PathBuf, line: Option<usize>) {
        if crate::legacy::workspace_extension(&path) {
            self.request_workspace(path);
            return;
        }
        let path = path.canonicalize().unwrap_or(path);
        if let Some(existing) = self
            .documents
            .iter()
            .position(|doc| doc.sheet.path.as_ref() == Some(&path))
        {
            self.activate_document(existing);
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
        let path = path.canonicalize().unwrap_or(path);
        if self
            .documents
            .iter()
            .enumerate()
            .any(|(other, document)| other != index && document.sheet.path.as_ref() == Some(&path))
        {
            self.notice("That path is open in a different worksheet.");
            return false;
        }
        let written = if choose {
            self.documents[index].sheet.save_as(path.clone())
        } else {
            self.documents[index].sheet.save(path.clone())
        };
        match written {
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
        self.save_worksheets(None)
    }

    pub(super) fn save_worksheets(&mut self, keep: Option<u64>) -> bool {
        for index in 0..self.documents.len() {
            let document = &self.documents[index];
            if Some(document.id) != keep && document.sheet.modified && !self.save_file(index, false)
            {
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

    pub(super) fn ask_close_worksheets(&mut self, keep: Option<u64>) {
        if self
            .documents
            .iter()
            .any(|doc| Some(doc.id) != keep && doc.sheet.modified)
        {
            self.confirm = Some(Confirm::CloseWorksheets(keep));
        } else {
            self.close_worksheets(keep);
        }
    }

    pub(super) fn close_worksheets(&mut self, keep: Option<u64>) {
        self.documents.retain(|doc| Some(doc.id) == keep);
        self.browser.outline.retain_only(keep);
        self.workbook.clear_positions();
        self.active = 0;
        if self.documents.is_empty() {
            self.new_document(String::new(), None);
        }
        self.dirty_snapshot = true;
    }

    pub(super) fn close_document(&mut self, index: usize) {
        let document = self.documents.remove(index);
        self.browser.outline.forget(document.id);
        self.workbook.forget(document.id);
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
        if self.connect.waiting_for_vault() {
            self.notice(
                "Wait for the credential store operation to finish before closing SQLTools.",
            );
            return;
        }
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
                    sheet.caret_column = Some(doc.editor.line_column.1);
                    sheet
                })
                .collect(),
        )
    }

    pub(super) fn restore(&mut self, workspace: Workspace) {
        self.documents.clear();
        self.browser.outline.retain_only(None);
        self.workbook.clear_positions();
        self.active = 0;
        for sheet in workspace.worksheets {
            self.add_document(sheet, None);
        }
        if self.documents.is_empty() {
            self.new_document(String::new(), None);
        }
        self.active = workspace.active.min(self.documents.len() - 1);
    }

    pub(super) fn clear_workspace(&mut self) {
        self.workspace_file = None;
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
        if crate::legacy::snapshot_extension(&path) {
            match Workspace::load(&path) {
                Ok(workspace) => self.append_snapshot(workspace),
                Err(error) => self.notice(format!("Could not open snapshot: {error}")),
            }
            return;
        }
        let path = path.canonicalize().unwrap_or(path);
        if !path.is_file() {
            self.notice("The workspace file is missing.");
            return;
        }
        let file = match self.open_workspace_lock(&path) {
            Ok(file) => file,
            Err(error) => {
                self.notice(format!("Could not open workspace: {error}"));
                return;
            }
        };
        match Workspace::load(&path) {
            Ok(workspace) => {
                self.restore(workspace);
                if let Some(file) = file {
                    self.workspace_file = Some(file);
                }
                remember(&mut self.preferences.recent_workspaces, path);
                self.persist_preferences();
                self.notice("Workspace opened.");
            }
            Err(error) => self.notice(format!("Could not open workspace: {error}")),
        }
    }

    pub(super) fn request_workspace(&mut self, path: PathBuf) {
        if !crate::legacy::snapshot_extension(&path)
            && self
                .documents
                .iter()
                .any(|document| document.sheet.modified)
        {
            self.pending_workspace = Some(path);
            self.confirm = Some(Confirm::OpenWorkspaceFile);
        } else {
            self.open_workspace(path);
        }
    }

    pub(super) fn save_workspace(&mut self, choose: bool) {
        let path = match (&self.workspace_file, choose) {
            (Some(file), false) => Some(file.path().to_owned()),
            _ => workspace_dialog()
                .set_file_name(format!("Workspace.{WORKSPACE_SUFFIX}"))
                .save_file(),
        };
        if let Some(path) = path {
            let path = path.canonicalize().unwrap_or(path);
            let file = match self.open_workspace_lock(&path) {
                Ok(file) => file,
                Err(error) => {
                    self.notice(format!("Could not save workspace: {error}"));
                    return;
                }
            };
            match self.snapshot().save(&path) {
                Ok(()) => {
                    if let Some(file) = file {
                        self.workspace_file = Some(file);
                    }
                    remember(&mut self.preferences.recent_workspaces, path);
                    self.persist_preferences();
                    self.notice("Workspace saved.");
                }
                Err(error) => self.notice(format!("Could not save workspace: {error}")),
            }
        }
    }

    fn open_workspace_lock(&self, path: &Path) -> std::io::Result<Option<OpenWorkspace>> {
        if self
            .workspace_file
            .as_ref()
            .is_some_and(|file| file.path() == path)
        {
            Ok(None)
        } else {
            OpenWorkspace::open(path.to_owned()).map(Some)
        }
    }

    pub(super) fn quick_save(&mut self) {
        let Some(path) = &self.storage else {
            self.notice("Application settings folder is unavailable.");
            return;
        };
        let directory = path.join("snapshots");
        let timestamp = time::OffsetDateTime::now_local()
            .unwrap()
            .format(&time::macros::format_description!(
                "[year]-[month]-[day]_[hour]-[minute]-[second]-[subsecond digits:3]"
            ))
            .unwrap();
        let name = format!("QS_{timestamp}_{}.oe-snapshot", std::process::id());
        let result = fs::create_dir_all(&directory)
            .and_then(|()| self.snapshot().save(&directory.join(name)));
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
        let directory = path.join("snapshots");
        let Some(snapshot) = FileDialog::new()
            .set_directory(if directory.is_dir() { &directory } else { path })
            .add_filter(
                "SQLTools snapshots",
                &["oe-snapshot", "oe-workspace", "sqltools-workspace", "json"],
            )
            .pick_file()
        else {
            return;
        };
        match Workspace::load(&snapshot) {
            Ok(workspace) => self.append_snapshot(workspace),
            Err(error) => self.notice(format!("Could not open snapshot: {error}")),
        }
    }

    pub(super) fn open_autosaved(&mut self) {
        let Some(file) = &self.recovery_file else {
            self.notice("No autosaved workspace is available.");
            return;
        };
        match Workspace::load(file.path()) {
            Ok(workspace) => self.append_snapshot(workspace),
            Err(error) => self.notice(format!("Could not open the autosaved workspace. {error}")),
        }
    }

    pub(super) fn copy_workspace(&mut self, context: &Context) {
        match self.snapshot().clipboard_text() {
            Ok(text) => {
                context.copy_text(text);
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
            match Workspace::from_clipboard(&text) {
                Ok(workspace) => self.append_snapshot(workspace),
                Err(error) => {
                    self.notice(format!("Clipboard does not contain a workspace: {error}"))
                }
            }
        }
    }

    fn append_snapshot(&mut self, workspace: Workspace) {
        let first = self.documents.len();
        let active = workspace
            .active
            .min(workspace.worksheets.len().saturating_sub(1));
        for mut sheet in workspace.worksheets {
            if self
                .documents
                .iter()
                .any(|doc| doc.sheet.path.is_some() && doc.sheet.path == sheet.path)
            {
                sheet.path = None;
                sheet.disk_version = None;
                sheet.modified = !sheet.text.is_empty();
            }
            self.add_document(sheet, None);
        }
        if first < self.documents.len() {
            self.active = first + active;
        }
        self.notice("Snapshot opened in new worksheets.");
    }

    pub(super) fn persist_preferences(&mut self) {
        if let Err(error) = self.write_preferences() {
            self.notice(format!("Could not save preferences: {error}"));
        }
    }

    pub(super) fn write_preferences(&mut self) -> std::io::Result<()> {
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        fs::create_dir_all(storage).and_then(|()| {
            let path = storage.join("preferences.json");
            if self.preferences.settings.keep_history {
                workspace::save_json(&path, &self.preferences)
            } else {
                let history = std::mem::take(&mut self.preferences.history);
                let result = workspace::save_json(&path, &self.preferences);
                self.preferences.history = history;
                result
            }
        })
    }

    pub(super) fn autosave(&mut self) {
        self.last_snapshot = Instant::now();
        if !self.dirty_snapshot {
            return;
        }
        self.persist_preferences();
        if self.preferences.settings.autosave {
            if self.recovery_file.is_none() {
                self.acquire_recovery_file();
            }
            if let Some(file) = &self.recovery_file
                && let Err(error) = self.snapshot().save(file.path())
            {
                self.notice(format!("Autosave failed: {error}"));
                return;
            }
        }
        self.dirty_snapshot = false;
    }

    pub(super) fn acquire_recovery_file(&mut self) {
        if let Some(storage) = &self.storage {
            match workspace::open_recovery(storage) {
                Ok(file) => self.recovery_file = Some(file),
                Err(error) => self.notice(format!("Could not open a recovery file: {error}")),
            }
        }
    }
}

fn file_reference(text: &str, caret: usize, selection: Range<usize>) -> Option<&str> {
    fn clean(value: &str) -> Option<&str> {
        let value = value.trim().trim_start_matches('@').trim();
        let value = [('"', '"'), ('\'', '\''), ('<', '>')]
            .into_iter()
            .find_map(|(left, right)| value.strip_prefix(left)?.strip_suffix(right))
            .unwrap_or(value);
        (!value.is_empty() && !value.contains(['\r', '\n', '\0'])).then_some(value)
    }
    if !selection.is_empty() {
        return clean(text.get(selection)?);
    }
    let start = text[..caret].rfind('\n').map_or(0, |line| line + 1);
    let line = text[start..]
        .split_once('\n')
        .map_or(&text[start..], |(line, _)| line);
    let relative = caret - start;
    let mut quoted = None;
    for (offset, character) in line.char_indices() {
        if let Some((start, closing)) = quoted {
            if character == closing {
                if (start..=offset + character.len_utf8()).contains(&relative) {
                    return clean(&line[start..offset + character.len_utf8()]);
                }
                quoted = None;
            }
        } else if matches!(character, '"' | '\'' | '<') {
            quoted = Some((offset, if character == '<' { '>' } else { character }));
        }
    }
    let boundary = |c: char| {
        c.is_whitespace() || matches!(c, '@' | '"' | '\'' | '<' | '>' | '(' | ')' | ',' | ';')
    };
    let left = line[..relative].rfind(boundary).map_or(0, |offset| {
        offset + line[offset..].chars().next().map_or(0, char::len_utf8)
    });
    let right = relative
        + line[relative..]
            .find(boundary)
            .unwrap_or(line.len() - relative);
    clean(&line[left..right])
}

fn find_reference(
    reference: &Path,
    directories: impl IntoIterator<Item = PathBuf>,
) -> Option<PathBuf> {
    let sql = reference
        .extension()
        .is_none()
        .then(|| reference.with_extension("sql"));
    if reference.is_absolute() {
        return [Some(reference), sql.as_deref()]
            .into_iter()
            .flatten()
            .find(|path| path.is_file())
            .map(Path::to_owned);
    }
    let mut visited = std::collections::HashSet::new();
    for directory in directories {
        if !visited.insert(directory.clone()) {
            continue;
        }
        for path in [Some(reference), sql.as_deref()].into_iter().flatten() {
            let candidate = directory.join(path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_file_at_cursor_opens_the_referenced_worksheet() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let parent = temp.path().join("start.sql");
        let child = temp.path().join("child worksheet.sql");
        let statement = "@@\"child worksheet.sql\"";
        fs::write(&parent, statement)?;
        fs::write(&child, "select 2 from dual;")?;
        let context = Context::default();
        let mut app = App::initialize(&context, None, vec![parent]);
        let document = app.document_mut();
        let at = statement.find("worksheet").unwrap();
        document.editor.select_bytes(&document.sheet.text, at..at);

        app.open_under_cursor();
        assert_eq!(app.documents.len(), 2);
        assert_eq!(app.document().name(), "child worksheet.sql");
        assert_eq!(app.document().sheet.text, "select 2 from dual;");
        Ok(())
    }

    #[test]
    fn worksheet_references_support_quotes_unicode_and_relative_search_order() -> std::io::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let first = temp.path().join("worksheet");
        let second = temp.path().join("path");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        let worksheet = first.join("café demo.sql");
        fs::write(&worksheet, "select 1 from dual;")?;
        fs::write(second.join("café demo.sql"), "select 2 from dual;")?;
        let text = "prompt start\n@@\"café demo\"\nprompt done";
        let caret = text.find("demo").unwrap();
        let reference = file_reference(text, caret, 0..0).unwrap();
        assert_eq!(reference, "café demo");
        assert_eq!(
            find_reference(Path::new(reference), [first, second]),
            Some(worksheet)
        );
        assert_eq!(
            file_reference(" @lib/init.sql;", 6, 0..0),
            Some("lib/init.sql")
        );
        assert!(file_reference(text, caret, 0..text.len()).is_none());
        Ok(())
    }

    #[test]
    fn close_others_saves_only_the_worksheets_being_closed() -> std::io::Result<()> {
        let files = tempfile::tempdir()?;
        let kept_path = files.path().join("kept.sql");
        let closed_path = files.path().join("closed.sql");
        fs::write(&kept_path, "-- kept original")?;
        fs::write(&closed_path, "-- closed original")?;
        let mut kept = Worksheet::open(kept_path.clone())?;
        let mut closed = Worksheet::open(closed_path.clone())?;
        kept.text = "-- kept draft".into();
        kept.modified = true;
        closed.text = "-- closed draft".into();
        closed.modified = true;

        let mut app = App::initialize(&Context::default(), None, Vec::new());
        app.restore(Workspace::new(0, vec![kept, closed]));
        let id = app.document().id;
        app.ask_close_worksheets(Some(id));
        assert!(matches!(app.confirm, Some(Confirm::CloseWorksheets(Some(kept))) if kept == id));
        assert_eq!(app.documents.len(), 2);

        assert!(app.save_worksheets(Some(id)));
        app.close_worksheets(Some(id));
        assert_eq!(app.documents.len(), 1);
        assert_eq!(app.document().sheet.text, "-- kept draft");
        assert!(app.document().sheet.modified);
        assert_eq!(fs::read_to_string(&kept_path)?, "-- kept original");
        assert_eq!(fs::read_to_string(&closed_path)?, "-- closed draft");
        Ok(())
    }
}
