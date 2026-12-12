use std::{fs, time::Instant};

use eframe::egui::{Context, Ui};

use super::{
    Action, App, DisplayOption, EditorCommand as Edit, ResultTab, SideTab,
    keymap::{CHORD_TIMEOUT, Dispatch, Keymap},
    print_dialog::{PrintMode, PrintTarget},
    workbook::{WindowLayout, WindowSwitch},
};

const CLASSIC: &str = include_str!("../../assets/classic.keymap");
const MICROSOFT: &str = include_str!("../../assets/classic-microsoft.keymap");
const MAX_KEYMAP_BYTES: u64 = 256 * 1024;
// The original worksheet accelerator table owns these two bindings.
const MENU_SHORTCUTS: &str = concat!(
    "Edit.FormatSQL Ctrl+K,E\n",
    "Edit.FormatSQLwithSettings Ctrl+Shift+K,E\n",
    "View.NextWorkArea Ctrl+F6\n",
    "View.PreviousWorkArea Ctrl+Shift+F6\n",
);

pub(super) fn load_keymap(source: &str) -> Result<(Keymap, bool), super::keymap::ParseError> {
    let mut map = Keymap::parse(source)?;
    let has_supported_shortcuts = map
        .entries()
        .iter()
        .any(|entry| entry.shortcut.is_some() && command(&entry.command).is_some());
    map.inherit_missing(Keymap::parse(MENU_SHORTCUTS)?);
    Ok((map, has_supported_shortcuts))
}

impl App {
    pub(super) fn custom_shortcut_label(&self, action: Action) -> Option<&str> {
        self.keymap
            .as_ref()?
            .entries()
            .iter()
            .find(|entry| entry.shortcut.is_some() && command(&entry.command) == Some(action))
            .map(|entry| entry.shortcut_label.as_str())
    }

    pub(super) fn keyboard_menu(&mut self, ui: &mut Ui) {
        ui.menu_button("Keyboard Shortcuts", |ui| {
            for (title, source) in [
                ("SQLTools Rust", None),
                ("Classic SQLTools", Some(CLASSIC)),
                ("Classic Microsoft Layout", Some(MICROSOFT)),
            ] {
                let selected = self.preferences.settings.keymap_text.as_deref() == source;
                if ui.selectable_label(selected, title).clicked() {
                    self.set_keymap(source.map(str::to_owned));
                    ui.close();
                }
            }
            if ui.button("Import Keymap…").clicked() {
                self.import_keymap();
                ui.close();
            }
        });
    }

    fn import_keymap(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("SQLTools keymap", &["keymap"])
            .pick_file()
        else {
            return;
        };
        match fs::metadata(&path) {
            Ok(metadata) if metadata.len() > MAX_KEYMAP_BYTES => {
                self.notice("The keymap file exceeds 256 KiB.");
                return;
            }
            Err(error) => {
                self.notice(format!("Could not open the keymap. {error}"));
                return;
            }
            _ => {}
        }
        match fs::read_to_string(path) {
            Ok(source) => self.set_keymap(Some(source)),
            Err(error) => self.notice(format!("Could not read the keymap. {error}")),
        }
    }

    fn set_keymap(&mut self, source: Option<String>) {
        let keymap = match source.as_deref().map(load_keymap).transpose() {
            Ok(Some((_, false))) => {
                self.notice("The keymap contains no supported shortcuts.");
                return;
            }
            Ok(keymap) => keymap.map(|(map, _)| map),
            Err(error) => {
                self.notice(error.to_string());
                return;
            }
        };
        self.preferences.settings.keymap_text = source;
        self.keymap = keymap;
        self.keymap_chord.clear();
        self.persist_preferences();
        self.notice("Keyboard shortcuts updated.");
    }

    pub(super) fn custom_shortcuts(&mut self, context: &Context) -> bool {
        let Some(keymap) = &self.keymap else {
            return false;
        };
        let now = Instant::now();
        let matched = context.input_mut(|input| {
            keymap.dispatch(&mut self.keymap_chord, &mut input.events, now, |name| {
                command(name).is_some()
            })
        });
        match matched {
            Dispatch::Matched(name) => {
                if let Some(action) = command(name)
                    && self.enabled(action)
                {
                    self.action(action, context);
                }
            }
            Dispatch::Waiting => context.request_repaint_after(CHORD_TIMEOUT),
            _ => {}
        }
        true
    }
}

fn command(name: &str) -> Option<Action> {
    use Action::Editor;
    Some(match name {
        "File.New" => Action::New,
        "File.Open" => Action::Open,
        "File.Reload" => Action::Reload,
        "File.Save" => Action::Save,
        "File.SaveAs" => Action::SaveAs,
        "File.SaveAll" => Action::SaveAll,
        "File.ShowFileLocation" => Action::RevealFile,
        "File.PrintSetup" | "File.PageSetup" => {
            Action::Print(PrintTarget::Worksheet, PrintMode::Setup)
        }
        "File.PrintPreview" => Action::Print(PrintTarget::Worksheet, PrintMode::Preview),
        "File.Print" => Action::Print(PrintTarget::Worksheet, PrintMode::Print),
        "File.Exit" => Action::Exit,
        "File.Close" => Action::Close,
        "File.CloseAll" => Action::CloseAll,
        "Edit.Undo" => Action::Undo,
        "Edit.Redo" => Action::Redo,
        "Edit.Cut" => Action::Cut,
        "Edit.Copy" => Action::Copy,
        "Edit.Paste" => Action::Paste,
        "Edit.PasteClipboardRing" => Action::PasteRing,
        "Edit.CutBookmarkedLines" => Action::CutBookmarks,
        "Edit.CopyBookmarkedLines" => Action::CopyBookmarks,
        "Edit.DeleteBookmarkedLines" => Action::DeleteBookmarks,
        "Edit.DeleteLine" => Editor(Edit::DeleteLine),
        "Edit.SelectWord" => Editor(Edit::SelectWord),
        "Edit.SelectLine" => Editor(Edit::SelectLine),
        "Edit.SelectAll" => Editor(Edit::SelectAll),
        "Edit.ScrollUp" => Editor(Edit::ScrollUp),
        "Edit.ScrollDown" => Editor(Edit::ScrollDown),
        "Edit.ScrollToCenter" => Editor(Edit::ScrollCenter),
        "Edit.DupLineOrSelection" => Action::Duplicate,
        "Edit.Find" | "Edit.Replace" => Action::Find,
        "Edit.FindNext" => Action::FindNext,
        "Edit.FindPrevious" => Action::FindPrevious,
        "Edit.FindSelectedNext" => Action::FindSelected(true),
        "Edit.FindSelectedPrevious" => Action::FindSelected(false),
        "Edit.GoTo" => Action::GoTo,
        "Edit.ToggleBookmark" => Action::ToggleBookmark,
        "Edit.NextBookmark" => Action::NextBookmark,
        "Edit.PreviousBookmark" => Action::PreviousBookmark,
        "Edit.RemoveallBookmarks" => Action::ClearBookmarks,
        "Edit.FindMatch" => Editor(Edit::FindMatch),
        "Edit.FindMatchSelect" => Editor(Edit::SelectMatch),
        "Edit.FindInFile" => Action::FindFiles,
        "Edit.Sort" => Editor(Edit::SortLines),
        "Edit.FormatSQL" => Action::Format,
        "Edit.FormatSQLwithSettings" => Action::FormatSettings,
        "Edit.IndentSelection" => Editor(Edit::Indent),
        "Edit.UndentSelection" => Editor(Edit::Unindent),
        "Edit.UntabifySelection" => Editor(Edit::Untabify),
        "Edit.TabifySelectionAll" => Editor(Edit::TabifyAll),
        "Edit.TabifySelectionLeading" => Editor(Edit::TabifyLeading),
        "Edit.NormalizeKeyword" => Editor(Edit::NormalizeKeywords),
        "Edit.Lowercase" => Action::Lower,
        "Edit.Uppercase" => Action::Upper,
        "Edit.Capitalize" => Editor(Edit::Capitalize),
        "Edit.InvertCase" => Editor(Edit::InvertCase),
        "Edit.CommentLine" | "Edit.UncommentLine" => Action::Comment,
        "Edit.ExpandTemplate" => Action::Complete,
        "Edit.Autocomplete" => Action::Autocomplete,
        "Edit.OpenFileUnderCursor" => Action::OpenUnderCursor,
        "Edit.DatetimeStamp" => Editor(Edit::InsertTimestamp),
        "Edit.JoinLines" => Editor(Edit::JoinLines),
        "Edit.SplitLine" => Editor(Edit::SplitLine),
        "Edit.RemoveBlankLines" => Editor(Edit::RemoveBlankLines),
        "Edit.RemoveExcessiveBlankLines" => Editor(Edit::RemoveExcessBlankLines),
        "Edit.TrimLeadingSpaces" => Editor(Edit::TrimLeading),
        "Edit.TrimExcessiveSpaces" => Editor(Edit::TrimExcess),
        "Edit.TrimTrailingSpaces" => Editor(Edit::TrimTrailing),
        "Edit.ColumnInsert" => Editor(Edit::FillColumn),
        "Edit.ColumnInsertNumber" => Editor(Edit::NumberColumn),
        "Edit.ColumnLeftJustify" => Editor(Edit::AlignColumnLeft),
        "Edit.ColumnCenterJustify" => Editor(Edit::AlignColumnCenter),
        "Edit.ColumnRightJustify" => Editor(Edit::AlignColumnRight),
        "Edit.StreamSelection" => Editor(Edit::StreamMode),
        "Edit.ColumnSelection" => Editor(Edit::ColumnMode),
        "Edit.ToggleSelectionMode" => Editor(Edit::ToggleColumnMode),
        "Edit.LineNumbers" => Action::ToggleDisplay(DisplayOption::LineNumbers),
        "Edit.Ruler" => Action::ToggleDisplay(DisplayOption::Ruler),
        "Edit.ColumnMarkers" => Action::ToggleDisplay(DisplayOption::ColumnMarkers),
        "Edit.SyntaxGutter" => Action::ToggleDisplay(DisplayOption::SyntaxGutter),
        "Edit.IndentGuide" => Action::ToggleDisplay(DisplayOption::IndentGuides),
        "Edit.VisibleSpaces" => Action::ToggleDisplay(DisplayOption::VisibleSpaces),
        "Edit.FileSettings" => Action::FileSettings,
        "Edit.PermanentSettings" | "Tools.SessionDdlGridSettings" => Action::Settings,
        "View.FilePanel" => Action::ShowSide(SideTab::Files),
        "View.ObjectTree" | "View.ObjectTreeSetFocus" => Action::ShowSide(SideTab::Viewer),
        "View.Properties" => Action::ShowSide(SideTab::Properties),
        "View.ObjectList" => Action::ShowSide(SideTab::Objects),
        "View.CodeOutline" => Action::ShowSide(SideTab::Outline),
        "View.NextWorkArea" => Action::CycleFocus(true),
        "View.PreviousWorkArea" => Action::CycleFocus(false),
        "View.FindInFiles" => Action::ShowResults(ResultTab::Find),
        "View.History" => Action::ShowResults(ResultTab::History),
        "View.OpenFiles" => Action::ShowSide(SideTab::OpenFiles),
        "View.NextPane" | "View.PrevPane" | "Window.NextPane" | "Window.PreviousPane" => {
            Editor(Edit::FocusOtherPane)
        }
        "Window.NewWindow" => Editor(Edit::SplitEditor),
        "Window.Cascade" => Action::ArrangeWindows(WindowLayout::Cascade),
        "Window.TileHorizontally" => Action::ArrangeWindows(WindowLayout::Horizontal),
        "Window.TileVertically" => Action::ArrangeWindows(WindowLayout::Vertical),
        "Window.ArrangeIcons" => Action::ArrangeIcons,
        "Window.NextTab" => Action::CycleResultTab(true),
        "Window.PreviousTab" => Action::CycleResultTab(false),
        "Window.LastWindow" => Action::SwitchWindow(WindowSwitch::Last),
        "Window.NextWindow" => Action::SwitchWindow(WindowSwitch::Next),
        "Window.PrevWindow" => Action::SwitchWindow(WindowSwitch::Previous),
        "Workspace.Copy" => Action::CopyWorkspace,
        "Workspace.Paste" => Action::PasteWorkspace,
        "Workspace.Save" => Action::SaveWorkspace,
        "Workspace.SaveAs" => Action::SaveWorkspaceAs,
        "Workspace.SaveQuick" => Action::QuickSave,
        "Workspace.Open" => Action::OpenWorkspace,
        "Workspace.OpenQuick" => Action::QuickOpen,
        "Workspace.OpenAutosaved" => Action::OpenAutosaved,
        "Workspace.OpenClose" => Action::ClearWorkspace,
        "Session.Connect" => Action::Connect,
        "Session.Reconnect" => Action::Reconnect,
        "Session.Disconnect" => Action::Disconnect,
        "Session.Cancel" => Action::Cancel,
        "Session.Commit" => Action::Commit,
        "Session.Rollback" => Action::Rollback,
        "Session.RefreshObjectCache" => Action::Refresh,
        "Session.ToggleReadOnly" => Action::ReadOnly,
        "Session.EnableDbmsOutput" => Action::OutputOn,
        "Session.EnableSessionStatistics" => Action::Stats,
        "Script.Execute" => Action::Script,
        "Script.ExecuteFromCursor" => Action::RunFrom,
        "Script.ExecuteCurrent" | "Script.ExecuteCurrentAlt" => Action::Run,
        "Script.ExecuteCurrentAndStep" => Action::RunStep,
        "Script.HaltOnError" => Action::HaltOnError,
        "Script.NextError" => Action::NextError,
        "Script.PreviousError" => Action::PreviousError,
        "Script.QuickQuery" => Action::QuickQuery,
        "Script.QuickCount" => Action::QuickCount,
        "Script.FindObject" => Action::FindObject,
        "Script.LoadDDL" | "Script.LoadDDLWithDbmsMetadata" => Action::LoadDdl,
        "Script.ExplainPlan" => Action::Explain,
        "Script.SubstitutionVariables" => Action::ToggleSubstitution,
        "Tools.ExtractSchemaDDL" => Action::Extract,
        "Tools.TableTransformationHelper" => Action::TransformTable,
        "Help.Help" | "Help.ContextHelp" | "Help.SqlHelp" => Action::Help,
        "Help.AboutOpenEditor" => Action::About,
        _ => {
            let (name, number) = name.rsplit_once('.')?;
            let index = number.parse::<usize>().ok().filter(|&value| value < 10)?;
            match name {
                "Edit.SetRandomBookmark" => Action::SetNumberedBookmark(index),
                "Edit.GetRandomBookmark" => Action::GoToNumberedBookmark(index),
                _ => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn inherited_menu_accelerators_respect_explicit_unbinding_and_conflicts() {
        let imported = "Edit.FormatSQL\nFile.New Ctrl+Shift+K,E\n";
        let (map, supported) = load_keymap(imported).unwrap();
        assert!(supported);
        assert!(
            map.entries()
                .iter()
                .any(|entry| entry.command == "Edit.FormatSQL" && entry.shortcut.is_none())
        );
        assert!(
            map.entries()
                .iter()
                .any(|entry| entry.command == "File.New" && entry.shortcut.is_some())
        );
    }

    #[test]
    fn loaded_keymap_dispatches_through_the_normal_app_actions() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.set_keymap(Some("File.New Ctrl+J\n".into()));
        let raw = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::J,
                physical_key: Some(egui::Key::J),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        };
        let mut frame = context.run_ui(raw, |ui| app.shortcuts(ui.ctx()));
        frame.textures_delta.clear();
        assert_eq!(app.documents.len(), 2);
    }
}
