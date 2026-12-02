use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Child,
    thread,
};

use eframe::egui::{self, Context, Ui};

use crate::launcher::{self, Config, Program};

pub(super) struct Launcher {
    path: PathBuf,
    config: Config,
    forwarded: Vec<OsString>,
    editor: Option<Editor>,
    error: Option<String>,
    backed_up: bool,
}

pub(crate) fn run(config: Option<PathBuf>, forwarded: Vec<OsString>) -> eframe::Result {
    let mut launcher = Launcher::open(config, forwarded);
    if let Some(program) = launcher.config.default_program() {
        match spawn(program, &launcher.forwarded) {
            Ok(_) => return Ok(()),
            Err(error) => launcher.error = Some(error.to_string()),
        }
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([640.0, 530.0])
        .with_min_inner_size([490.0, 360.0]);
    if let Some(icon) = super::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    eframe::run_native(
        "SQLTools Launcher",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(LauncherWindow(launcher)))),
    )
}

struct LauncherWindow(Launcher);

impl eframe::App for LauncherWindow {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if self.0.show(ui.ctx()) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl Launcher {
    pub(super) fn open(path: Option<PathBuf>, forwarded: Vec<OsString>) -> Self {
        let path = path.unwrap_or_else(launcher::default_path);
        let mut launcher = Self {
            path,
            config: Config::default(),
            forwarded,
            editor: None,
            error: None,
            backed_up: false,
        };
        launcher.load();
        launcher
    }

    pub(super) fn show(&mut self, context: &Context) -> bool {
        let editing = self.editor.is_some();
        let modal = egui::Modal::new(egui::Id::unique("sqltools_launcher")).show(context, |ui| {
            ui.set_width(440.0);
            let close = if editing {
                self.show_editor(ui);
                false
            } else {
                self.show_choices(ui)
            };
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            close
        });
        modal.inner || !editing && modal.should_close()
    }

    fn show_choices(&mut self, ui: &mut Ui) -> bool {
        ui.heading("SQLTools Launcher");
        ui.label("Select the configuration to execute");
        let mut launch = None;
        egui::ScrollArea::vertical()
            .max_height(265.0)
            .show(ui, |ui| {
                for (index, program) in self.config.programs.iter().enumerate() {
                    let label = program.label(self.config.detailed_labels);
                    let is_default =
                        !self.config.default_id.is_empty() && self.config.default_id == program.id;
                    let button = egui::Button::new(label).selected(is_default);
                    if ui.add_sized([ui.available_width(), 28.0], button).clicked() {
                        launch = Some(index);
                    }
                }
            });
        if self.config.programs.is_empty() {
            ui.label("Add a program in Edit Configurations.");
        }
        let mut close = false;
        ui.horizontal(|ui| {
            if ui.button("Edit Configurations…").clicked() {
                self.error = None;
                self.editor = Some(Editor::new(self.config.clone()));
            }
            if ui.button("Open XML…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Launcher XML", &["xml"])
                    .pick_file()
            {
                self.path = path;
                self.load();
            }
            close = ui.button("Close").clicked();
        });
        ui.label(self.path.display().to_string());
        if let Some(index) = launch {
            match spawn(&self.config.programs[index], &self.forwarded) {
                Ok(mut child) => {
                    let _ = thread::Builder::new()
                        .name("sqltools-launcher".into())
                        .spawn(move || {
                            let _ = child.wait();
                        });
                    close = true;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        close
    }

    fn show_editor(&mut self, ui: &mut Ui) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        match editor.show(ui) {
            EditorAction::None => {}
            EditorAction::Cancel => {
                self.editor = None;
                self.error = None;
            }
            EditorAction::Save => match editor.config.save(&self.path, !self.backed_up) {
                Ok(()) => {
                    self.backed_up = true;
                    self.config = self
                        .editor
                        .take()
                        .expect("configuration editor is open")
                        .config;
                    self.error = None;
                }
                Err(error) => self.error = Some(error.to_string()),
            },
        }
    }

    fn load(&mut self) {
        self.backed_up = false;
        self.error = None;
        self.config = Config::default();
        match Config::load(&self.path) {
            Ok(config) => self.config = config,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => self.error = Some(error.to_string()),
        }
    }
}

fn spawn(program: &Program, forwarded: &[OsString]) -> io::Result<Child> {
    program.command(forwarded)?.spawn()
}

enum EditorAction {
    None,
    Save,
    Cancel,
}

struct Editor {
    config: Config,
    selected: Option<usize>,
    program_edit: Option<ProgramEdit>,
    pending_delete: bool,
}

struct ProgramEdit {
    index: Option<usize>,
    program: Program,
}

impl Editor {
    fn new(config: Config) -> Self {
        Self {
            config,
            selected: None,
            program_edit: None,
            pending_delete: false,
        }
    }

    fn show(&mut self, ui: &mut Ui) -> EditorAction {
        ui.heading("Edit Configurations");
        if let Some(edit) = self.program_edit.as_mut() {
            let action = edit.show(ui);
            if !matches!(action, EditorAction::None)
                && let Some(edit) = self.program_edit.take()
                && matches!(action, EditorAction::Save)
            {
                if let Some(index) = edit.index {
                    let previous = &mut self.config.programs[index];
                    if !self.config.default_id.is_empty() && previous.id == self.config.default_id {
                        self.config.default_id.clone_from(&edit.program.id);
                    }
                    *previous = edit.program;
                } else {
                    self.selected = Some(self.config.programs.len());
                    self.config.programs.push(edit.program);
                }
            }
            return EditorAction::None;
        }

        if self.pending_delete
            && let Some(index) = self.selected
        {
            ui.label(format!(
                "Remove {} from the launcher?",
                self.config.programs[index].name
            ));
            ui.horizontal(|ui| {
                if ui.button("Remove").clicked() {
                    let program = self.config.programs.remove(index);
                    if self.config.default_id == program.id {
                        self.config.default_id.clear();
                    }
                    self.selected = None;
                    self.pending_delete = false;
                }
                if ui.button("Cancel").clicked() {
                    self.pending_delete = false;
                }
            });
            return EditorAction::None;
        }

        ui.checkbox(&mut self.config.detailed_labels, "Detailed labels");
        egui::ScrollArea::vertical()
            .max_height(190.0)
            .show(ui, |ui| {
                for (index, program) in self.config.programs.iter().enumerate() {
                    let label = if !self.config.default_id.is_empty()
                        && self.config.default_id == program.id
                    {
                        format!("{} (default)", program.name)
                    } else {
                        program.name.clone()
                    };
                    let selection = ui.selectable_value(&mut self.selected, Some(index), label);
                    if selection.double_clicked() {
                        self.program_edit = Some(ProgramEdit {
                            index: Some(index),
                            program: program.clone(),
                        });
                    }
                }
            });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Add…").clicked() {
                self.program_edit = Some(ProgramEdit {
                    index: None,
                    program: self.config.new_program(),
                });
            }
            ui.add_enabled_ui(self.selected.is_some(), |ui| {
                if let Some(index) = self.selected {
                    let program = &self.config.programs[index];
                    if ui.button("Edit…").clicked() {
                        self.program_edit = Some(ProgramEdit {
                            index: Some(index),
                            program: program.clone(),
                        });
                    }
                    if ui.button("Remove…").clicked() {
                        self.pending_delete = true;
                    }
                    if ui
                        .add_enabled(!program.id.is_empty(), egui::Button::new("Set Default"))
                        .clicked()
                    {
                        self.config.default_id.clone_from(&program.id);
                    }
                }
            });
            if ui
                .add_enabled(
                    !self.config.default_id.is_empty(),
                    egui::Button::new("Clear Default"),
                )
                .clicked()
            {
                self.config.default_id.clear();
            }
        });
        ui.separator();
        actions(ui, "Save Changes", true)
    }
}

impl ProgramEdit {
    fn show(&mut self, ui: &mut Ui) -> EditorAction {
        let program = &mut self.program;
        egui::Grid::new("launcher_program").show(ui, |ui| {
            ui.label("ID");
            ui.text_edit_singleline(&mut program.id);
            ui.end_row();
            ui.label("Name");
            ui.text_edit_singleline(&mut program.name);
            ui.end_row();
            ui.label("Executable");
            path_field(ui, &mut program.executable, false);
            ui.end_row();
            environment(ui, "ORACLE_BIN_PATH", &mut program.oracle_bin_path, true);
            environment(ui, "ORACLE_HOME", &mut program.oracle_home, true);
            environment(ui, "TNS_ADMIN", &mut program.tns_admin, true);
            environment(ui, "NLS_LANG", &mut program.nls_lang, false);
        });
        ui.separator();
        actions(
            ui,
            "OK",
            !program.name.trim().is_empty() && !program.executable.trim().is_empty(),
        )
    }
}

fn actions(ui: &mut Ui, accept: &str, enabled: bool) -> EditorAction {
    ui.horizontal(|ui| {
        if ui.add_enabled(enabled, egui::Button::new(accept)).clicked() {
            EditorAction::Save
        } else if ui.button("Cancel").clicked() {
            EditorAction::Cancel
        } else {
            EditorAction::None
        }
    })
    .inner
}

fn environment(ui: &mut Ui, label: &str, value: &mut Option<String>, path: bool) {
    let mut enabled = value.is_some();
    if ui.checkbox(&mut enabled, label).changed() {
        *value = enabled.then(String::new);
    }
    if let Some(value) = value {
        if path {
            path_field(ui, value, true);
        } else {
            ui.text_edit_singleline(value);
        }
    } else {
        ui.label("Use inherited value");
    }
    ui.end_row();
}

fn path_field(ui: &mut Ui, value: &mut String, directory: bool) {
    ui.horizontal(|ui| {
        ui.text_edit_singleline(value);
        if ui.button("Browse…").clicked() {
            let mut picker = rfd::FileDialog::new();
            let path = Path::new(value);
            let folder = if directory { Some(path) } else { path.parent() };
            if let Some(folder) = folder.filter(|folder| folder.is_dir()) {
                picker = picker.set_directory(folder);
            }
            let selected = if directory {
                picker.pick_folder()
            } else {
                picker.pick_file()
            };
            if let Some(selected) = selected {
                *value = selected.to_string_lossy().into_owned();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_imported_choices_and_the_configuration_editor() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sqlt-launcher.xml");
        let config = Config {
            programs: vec![Program {
                id: "qa".into(),
                name: "QA Launcher Example".into(),
                executable: "./sample-not-executed".into(),
                oracle_home: Some("example-home".into()),
                ..Program::default()
            }],
            default_id: "qa".into(),
            detailed_labels: true,
        };
        config.save(&path, false)?;
        let mut launcher = Launcher::open(Some(path), Vec::new());
        let context = Context::default();
        let screenshot_text = |launcher: &mut Launcher| {
            let mut text = String::new();
            for _ in 0..2 {
                let mut frame = context.run_ui(egui::RawInput::default(), |ui| {
                    assert!(!launcher.show(ui.ctx()));
                });
                frame.textures_delta.clear();
                text = frame
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            text
        };
        let choices = screenshot_text(&mut launcher);
        assert!(choices.contains("QA Launcher Example"), "{choices}");
        assert!(choices.contains("ORACLE_HOME=example-home"), "{choices}");
        launcher.editor = Some(Editor::new(launcher.config.clone()));
        let editor = screenshot_text(&mut launcher);
        assert!(editor.contains("QA Launcher Example (default)"), "{editor}");
        assert!(editor.contains("Save Changes"), "{editor}");
        Ok(())
    }
}
