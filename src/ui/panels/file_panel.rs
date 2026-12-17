use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

use eframe::egui::{self, Context, Ui, vec2};

use super::{App, Toolbar, bar_frame, list_row_height};
use crate::ui::{
    files::show_file_manager,
    open_files::display_path,
    source_control,
    theme::{NEW_FILE_ICON, OPEN_FOLDER_ICON, SmallIcon},
};

const DIRECTORY_LIMIT: usize = 2_000;

struct Entry {
    path: PathBuf,
    depth: usize,
    directory: bool,
    expanded: bool,
}

fn read_folder(path: &Path, depth: usize) -> io::Result<Vec<Entry>> {
    let mut entries = fs::read_dir(path)?
        .filter_map(Result::ok)
        .filter(|item| !item.file_name().to_string_lossy().starts_with('.'))
        .take(DIRECTORY_LIMIT + 1)
        .map(|item| {
            let path = item.path();
            let directory = item.file_type().map_or_else(
                |_| path.is_dir(),
                |kind| kind.is_dir() || (kind.is_symlink() && path.is_dir()),
            );
            Entry {
                path,
                depth,
                directory,
                expanded: false,
            }
        })
        .collect::<Vec<_>>();
    entries.sort_by_cached_key(|item| {
        (
            !item.directory,
            item.path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase(),
        )
    });
    Ok(entries)
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Filter {
    #[default]
    All,
    Scripts,
    Workspaces,
}

impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All files (*.*)",
            Self::Scripts => "SQL and PL/SQL",
            Self::Workspaces => "Workspaces and snapshots",
        }
    }

    fn matches(self, entry: &Entry) -> bool {
        if entry.directory || self == Self::All {
            return true;
        }
        let extension = entry.path.extension().unwrap_or_default().to_string_lossy();
        let allowed: &[&str] = match self {
            Self::Scripts => &[
                "sql", "pls", "plsql", "pks", "pkb", "pck", "prc", "fnc", "trg", "vw", "typ", "tpb",
            ],
            Self::Workspaces => return crate::legacy::workspace_extension(&entry.path),
            Self::All => return true,
        };
        allowed
            .iter()
            .any(|ext| extension.eq_ignore_ascii_case(ext))
    }
}

struct Pending {
    path: PathBuf,
    parent: Option<usize>,
    result: Receiver<io::Result<Vec<Entry>>>,
}

#[derive(Default)]
pub(super) struct FileTree {
    entries: Vec<Entry>,
    visible: Vec<usize>,
    filter: Filter,
    pending: Option<Pending>,
    initialized: bool,
    reset_scroll: bool,
}

impl FileTree {
    fn reveal(&mut self, path: &Path) -> bool {
        let Some(index) = self.entries.iter().position(|item| item.path == path) else {
            return false;
        };
        if !self.filter.matches(&self.entries[index]) {
            self.filter = Filter::All;
            self.refilter();
        }
        self.reset_scroll = true;
        true
    }

    fn refilter(&mut self) {
        self.visible.clear();
        self.visible.extend(
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| self.filter.matches(entry))
                .map(|(index, _)| index),
        );
    }

    fn populate(&mut self, parent: Option<usize>, entries: Vec<Entry>) {
        if let Some(index) = parent {
            self.entries[index].expanded = true;
            self.entries.splice(index + 1..index + 1, entries);
        } else {
            self.entries = entries;
            self.reset_scroll = true;
        }
        self.refilter();
    }

    fn collapse(&mut self, index: usize) {
        self.entries[index].expanded = false;
        let depth = self.entries[index].depth;
        let children = self.entries[index + 1..]
            .iter()
            .take_while(|item| item.depth > depth)
            .count();
        self.entries.drain(index + 1..index + 1 + children);
        self.refilter();
    }

    fn start(&mut self, path: PathBuf, parent: Option<usize>, context: &Context) -> io::Result<()> {
        // Serialize reads so an expansion always refers to the same parent row.
        if self.pending.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "A folder is still loading.",
            ));
        }
        self.initialized = true;
        let depth = parent.map_or(0, |index| self.entries[index].depth + 1);
        let root = path.clone();
        let wake = context.clone();
        let (send, result) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("file-panel".to_owned())
            .spawn(move || {
                if send.send(read_folder(&root, depth)).is_ok() {
                    wake.request_repaint();
                }
            })?;
        self.pending = Some(Pending {
            path,
            parent,
            result,
        });
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn fixture(name: &str, count: usize) -> Self {
        let mut tree = Self {
            initialized: true,
            ..Default::default()
        };
        tree.populate(
            None,
            (0..count)
                .map(|_| Entry {
                    path: name.into(),
                    depth: 0,
                    directory: false,
                    expanded: false,
                })
                .collect(),
        );
        tree
    }
}

impl App {
    pub(in crate::ui) fn locate_worksheet(&mut self, context: &Context) {
        let Some(path) = self.document().sheet.path.clone() else {
            return;
        };
        self.show_side_tab(super::SideTab::Files, context);
        let tree = &mut self.browser.files;
        if !tree.reveal(&path)
            && let Some(parent) = path.parent()
        {
            tree.filter = Filter::All;
            tree.refilter();
            self.load_browser_folder(parent.to_path_buf(), context);
        }
    }

    pub(super) fn load_browser_folder(&mut self, path: PathBuf, context: &Context) {
        if let Err(error) = self.browser.files.start(path, None, context) {
            self.notice(format!("Could not open folder: {error}"));
        }
    }

    fn poll_folder(&mut self) {
        let tree = &mut self.browser.files;
        let Some(pending) = tree.pending.take() else {
            return;
        };
        match pending.result.try_recv() {
            Ok(Ok(mut entries)) => {
                let truncated = entries.len() > DIRECTORY_LIMIT;
                entries.truncate(DIRECTORY_LIMIT);
                tree.populate(pending.parent, entries);
                if pending.parent.is_none() {
                    self.browser.folder = Some(pending.path);
                }
                if truncated {
                    self.notice(format!(
                        "Only the first {DIRECTORY_LIMIT} entries are shown."
                    ));
                }
            }
            Ok(Err(error)) => self.notice(format!("Could not open folder: {error}")),
            Err(TryRecvError::Empty) => tree.pending = Some(pending),
            Err(TryRecvError::Disconnected) => self.notice("Folder listing interrupted."),
        }
    }

    fn folder_controls(&mut self, ui: &mut Ui) {
        let current = self.documents[self.active]
            .sheet
            .path
            .as_deref()
            .and_then(Path::parent);
        let mut folder = None;
        let mut toggle = None;
        if !self.browser.files.initialized {
            folder = current
                .map(Path::to_path_buf)
                .or_else(|| std::env::current_dir().ok());
            self.browser.files.initialized = true;
        }
        let root = self.browser.folder.as_deref();
        let favorites = &self.preferences.settings.favorite_folders;
        bar_frame(ui, 4, 3).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let icon =
                    self.icons
                        .image(Toolbar::File, OPEN_FOLDER_ICON, ui.visuals().dark_mode);
                if ui
                    .add(egui::Button::opt_image_and_text(icon, Some("Open…".into())).small())
                    .on_hover_text("Open Folder…")
                    .clicked()
                {
                    folder = rfd::FileDialog::new().pick_folder();
                }
                let parent = root.and_then(Path::parent);
                if SmallIcon::ParentFolder.button(ui, parent.is_some()) {
                    folder = parent.map(Path::to_path_buf);
                }
                ui.menu_button("Folders", |ui| {
                    if ui
                        .add_enabled(
                            current.is_some(),
                            egui::Button::new("Active worksheet folder"),
                        )
                        .clicked()
                    {
                        folder = current.map(Path::to_path_buf);
                        ui.close();
                    }
                    if let Some(path) = root {
                        let label = if favorites.iter().any(|item| item == path) {
                            "Remove from Favorites"
                        } else {
                            "Add to Favorites"
                        };
                        if ui.button(label).clicked() {
                            toggle = Some(path.to_path_buf());
                            ui.close();
                        }
                        if ui.button("Refresh").clicked() {
                            folder = Some(path.to_path_buf());
                            ui.close();
                        }
                    }
                    if !favorites.is_empty() {
                        ui.separator();
                        ui.weak("Favorites");
                        egui::ScrollArea::vertical()
                            .max_height(250.0)
                            .show(ui, |ui| {
                                ui.set_max_width(360.0);
                                for path in favorites {
                                    let name = display_path(path);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .small_button("×")
                                            .on_hover_text("Remove from Favorites")
                                            .clicked()
                                        {
                                            toggle = Some(path.clone());
                                            ui.close();
                                        }
                                        if ui
                                            .add(egui::Button::new(name.as_ref()).truncate())
                                            .on_hover_text(name.as_ref())
                                            .clicked()
                                        {
                                            folder = Some(path.clone());
                                            ui.close();
                                        }
                                    });
                                }
                            });
                    }
                });
                if self.browser.files.pending.is_some() {
                    ui.spinner();
                }
            });
            if let Some(path) = root {
                let label = display_path(path);
                ui.add(egui::Label::new(label.as_ref()).truncate())
                    .on_hover_text(label.as_ref());
            }
        });
        if let Some(path) = toggle {
            let favorites = &mut self.preferences.settings.favorite_folders;
            if let Some(index) = favorites.iter().position(|item| item == &path) {
                favorites.remove(index);
            } else {
                favorites.push(path);
            }
            self.persist_preferences();
        }
        if let Some(path) = folder {
            self.load_browser_folder(path, ui.ctx());
        }
    }

    pub(super) fn file_panel(&mut self, ui: &mut Ui) {
        self.poll_folder();
        self.folder_controls(ui);
        let mut open = None;
        let mut folder = None;
        let mut toggle = None;
        let mut source_control = None;
        let mut file_manager_error = None;
        let dark = ui.visuals().dark_mode;
        let active = self.documents[self.active].sheet.path.as_ref();
        let tree = &mut self.browser.files;
        egui::Panel::bottom("file-filter")
            .resizable(false)
            .frame(bar_frame(ui, 3, 3))
            .show(ui, |ui| {
                let initial = tree.filter;
                egui::ComboBox::from_id_salt("file-type")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(tree.filter.label())
                    .show_ui(ui, |ui| {
                        for filter in [Filter::All, Filter::Scripts, Filter::Workspaces] {
                            ui.selectable_value(&mut tree.filter, filter, filter.label());
                        }
                    });
                if initial != tree.filter {
                    tree.refilter();
                    tree.reset_scroll = true;
                }
            });
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.spacing_mut().button_padding = vec2(3.0, 1.0);
        let row_height = list_row_height(ui);
        let mut files = egui::ScrollArea::vertical()
            .id_salt("files")
            .auto_shrink([false; 2]);
        if std::mem::take(&mut tree.reset_scroll) {
            let offset = active
                .and_then(|path| {
                    tree.visible
                        .iter()
                        .position(|&index| tree.entries[index].path == *path)
                })
                .map_or(0.0, |row| {
                    let stride = row_height + ui.spacing().item_spacing.y;
                    (row as f32 * stride - ui.available_height() * 0.5).max(0.0)
                });
            files = files.vertical_scroll_offset(offset);
        }
        files.show_rows(ui, row_height, tree.visible.len(), |ui, rows| {
            for &index in &tree.visible[rows] {
                let entry = &tree.entries[index];
                let path = &entry.path;
                let directory = entry.directory;
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                let icon = self.icons.image(
                    Toolbar::File,
                    if directory {
                        OPEN_FOLDER_ICON
                    } else {
                        NEW_FILE_ICON
                    },
                    dark,
                );
                let selected = active == Some(path);
                let response = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        ui.add_space(
                            3.0 + (entry.depth as f32 * 13.0).min(ui.available_width() * 0.5),
                        );
                        if directory {
                            let symbol = if entry.expanded { "−" } else { "+" };
                            if ui
                                .add_enabled(
                                    tree.pending.is_none(),
                                    egui::Button::new(symbol).small().min_size(vec2(14.0, 14.0)),
                                )
                                .on_hover_text(if entry.expanded { "Collapse" } else { "Expand" })
                                .clicked()
                            {
                                toggle = Some(index);
                            }
                        } else {
                            ui.add_space(15.0);
                        }
                        crate::ui::theme::list_button(
                            ui,
                            icon,
                            name.as_ref(),
                            selected,
                            vec2(ui.available_width(), row_height),
                        )
                        .on_hover_text(display_path(path).as_ref())
                    })
                    .inner;
                if response.double_clicked() {
                    if directory {
                        folder = Some(path.clone());
                    } else {
                        open = Some(path.clone());
                    }
                }
                response.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        if directory {
                            folder = Some(path.clone());
                        } else {
                            open = Some(path.clone());
                        }
                        ui.close();
                    }
                    if ui.button("Show File Location").clicked() {
                        if let Err(error) = show_file_manager(path, true) {
                            file_manager_error = Some(error);
                        }
                        ui.close();
                    }
                    if ui.button("Copy File Location").clicked() {
                        ui.ctx().copy_text(path.display().to_string());
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Refresh").clicked() {
                        folder = self.browser.folder.clone();
                        ui.close();
                    }
                    if let Some(request) =
                        source_control::menu(ui, path, &self.preferences.settings)
                    {
                        source_control = Some(request);
                    }
                });
            }
        });
        if let Some(index) = toggle {
            if tree.entries[index].expanded {
                tree.collapse(index);
            } else if let Err(error) =
                tree.start(tree.entries[index].path.clone(), Some(index), ui.ctx())
            {
                self.notice(format!("Could not expand folder: {error}"));
            }
        }
        if let Some(error) = file_manager_error {
            self.notice(format!("Could not show the file location. {error}"));
        }
        if let Some(path) = folder {
            self.load_browser_folder(path, ui.ctx());
        }
        if let Some(path) = open {
            self.open_file(path, None);
        }
        if let Some(request) = source_control {
            self.run_source_control(ui.ctx(), request);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_tree_filters_preserve_ancestors_and_collapsing_removes_only_descendants()
    -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let nested = root.join("scripts").join("ddl");
        fs::create_dir_all(&nested)?;
        for path in [
            root.join("a.txt"),
            root.join(".hidden"),
            root.join("z.sqltools-workspace"),
            nested.join("view.SQL"),
            nested.join("notes.md"),
            nested.join("proc.pKb"),
        ] {
            fs::write(path, "")?;
        }
        let mut tree = FileTree::default();
        tree.populate(None, read_folder(root, 0)?);
        assert_eq!(tree.entries.len(), 3);
        assert!(tree.entries[0].directory);
        tree.populate(Some(0), read_folder(&root.join("scripts"), 1)?);
        tree.populate(Some(1), read_folder(&nested, 2)?);
        tree.filter = Filter::Scripts;
        tree.refilter();
        assert_eq!(tree.visible, [0, 1, 3, 4]);
        tree.filter = Filter::Workspaces;
        tree.refilter();
        assert_eq!(tree.visible, [0, 1, 6]);
        assert!(tree.reveal(&nested.join("view.SQL")));
        assert_eq!(tree.visible.len(), 7);
        assert!(tree.entries[1].expanded && tree.reset_scroll);
        tree.filter = Filter::Workspaces;
        tree.collapse(0);
        assert_eq!(tree.visible, [0, 2]);
        assert!(!tree.entries[0].expanded);
        assert!(tree.entries[2].path.ends_with("z.sqltools-workspace"));
        Ok(())
    }
}
