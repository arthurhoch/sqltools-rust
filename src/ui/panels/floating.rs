use eframe::egui::{
    self, Align, CentralPanel, Context, Frame, Key, Modifiers, RichText, Sense, Ui,
    ViewportBuilder, ViewportClass, ViewportCommand, ViewportId,
};

use super::{App, SideTab, bar_frame, outline};
use crate::ui::{Action, editor, open_files, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Dock {
    Combined,
    Left,
    Right,
}

impl Dock {
    fn contains(self, tab: SideTab) -> bool {
        match self {
            Self::Combined => true,
            Self::Right => matches!(tab, SideTab::Viewer | SideTab::Properties),
            Self::Left => !Self::Right.contains(tab),
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Placement {
    #[default]
    Docked,
    Floating(bool),
    AutoHide,
    Hidden,
}

#[derive(Clone, Copy)]
enum PanelAction {
    Float,
    Dock,
    AutoHide,
    Hide,
    HideSidebar,
    Collapse,
    Show(SideTab),
    RefreshObjects,
    FilterObjects,
    ChooseFolder,
    ParentFolder,
    RefreshFolder,
    Worksheet(crate::ui::Action),
    RefreshDetails,
    CopyObjectName,
    Outline(outline::Expansion),
}

impl SideTab {
    fn viewport(self) -> ViewportId {
        ViewportId::from_hash_of(("sqltools-side-panel", self.title()))
    }

    fn shortcut(self) -> Key {
        match self {
            Self::Objects => Key::Num3,
            Self::Viewer => Key::Num1,
            Self::Outline => Key::Num4,
            Self::Files => Key::Num0,
            Self::OpenFiles => Key::Num9,
            Self::Properties => Key::Num2,
        }
    }
}

impl App {
    fn side_placement(&self, tab: SideTab) -> Placement {
        self.browser
            .placement
            .get(&tab)
            .copied()
            .unwrap_or_default()
    }

    fn select_docked_tab(&mut self, tab: SideTab) {
        self.browser.tab = tab;
        if Dock::Right.contains(tab) {
            self.browser.right_tab = tab;
        } else {
            self.browser.left_tab = tab;
        }
        self.browser.auto_hide_open = None;
    }

    fn active_docked_tab(&self, dock: Dock) -> Option<SideTab> {
        let active = match dock {
            Dock::Combined => self.browser.tab,
            Dock::Left => self.browser.left_tab,
            Dock::Right => self.browser.right_tab,
        };
        std::iter::once(active)
            .chain(SideTab::ITEMS.map(|(tab, _)| tab))
            .find(|&tab| dock.contains(tab) && self.side_placement(tab) == Placement::Docked)
    }

    pub(in crate::ui) fn docked_panels(&mut self, ui: &mut Ui) {
        self.browser_rect = None;
        self.viewer_rect = None;
        self.browser.tab_focus = None;
        self.browser.viewer_focus = None;
        if !self.show_browser {
            return;
        }
        // Keep at least 480 points for the worksheet when both docks are open.
        let split = self.preferences.settings.classic_layout && ui.available_width() >= 900.0;
        let left = if split { Dock::Left } else { Dock::Combined };
        let right_open = split && self.active_docked_tab(Dock::Right).is_some();
        if let Some(tab) = self.active_docked_tab(left) {
            let reserved = if right_open { 680.0 } else { 420.0 };
            let max = (ui.available_width() - reserved).clamp(200.0, 470.0);
            self.browser_rect = Some(
                egui::Panel::left(("browser", left))
                    .default_size(if split { 200.0 } else { 260.0 })
                    .size_range(200.0..=max)
                    .resizable(true)
                    .frame(Frame::new().fill(ui.visuals().extreme_bg_color))
                    .show(ui, |ui| self.side_panel(ui, left, tab))
                    .response
                    .rect,
            );
        }
        if split && let Some(tab) = self.active_docked_tab(Dock::Right) {
            let max = (ui.available_width() - 480.0).clamp(200.0, 470.0);
            self.viewer_rect = Some(
                egui::Panel::right("object-viewer")
                    .default_size(200.0)
                    .size_range(200.0..=max)
                    .resizable(true)
                    .frame(Frame::new().fill(ui.visuals().extreme_bg_color))
                    .show(ui, |ui| self.side_panel(ui, Dock::Right, tab))
                    .response
                    .rect,
            );
        }
    }

    pub(in crate::ui) fn present_side_tab(&mut self, tab: SideTab) {
        match self.side_placement(tab) {
            Placement::Floating(_) => {
                self.browser
                    .placement
                    .insert(tab, Placement::Floating(true));
            }
            Placement::AutoHide => {
                self.show_browser = true;
                self.browser.auto_hide_open = Some(tab);
            }
            Placement::Docked | Placement::Hidden => {
                self.browser.placement.remove(&tab);
                self.select_docked_tab(tab);
                self.show_browser = true;
            }
        }
    }

    pub(in crate::ui) fn open_side_tab(&mut self, tab: SideTab, context: &Context) {
        if tab == SideTab::Properties
            && self.side_placement(tab) != Placement::Floating(true)
            && self.browser.tab == SideTab::Objects
        {
            self.describe_selected_properties();
        }
        match self.side_placement(tab) {
            Placement::Floating(true) => self.place_side_tab(tab, Placement::Floating(false)),
            Placement::AutoHide
                if self.show_browser && self.browser.auto_hide_open == Some(tab) =>
            {
                self.browser.auto_hide_open = None;
            }
            _ => self.show_side_tab(tab, context),
        }
    }

    pub(super) fn show_side_tab(&mut self, tab: SideTab, context: &Context) {
        self.present_side_tab(tab);
        if self.side_placement(tab) == Placement::Floating(true) {
            self.browser.floating_focus = Some(tab);
        } else if tab == SideTab::OpenFiles {
            open_files::focus(context);
        }
    }

    fn place_side_tab(&mut self, tab: SideTab, placement: Placement) {
        self.browser.placement.insert(tab, placement);
        if self.browser.floating_focus == Some(tab) {
            self.browser.floating_focus = None;
        }
        if self.browser.auto_hide_open == Some(tab) {
            self.browser.auto_hide_open = None;
        }
        if self.browser.tab == tab {
            self.browser.tab_focus = None;
            if let Some((next, _)) = SideTab::ITEMS
                .into_iter()
                .find(|(tab, _)| self.side_placement(*tab) == Placement::Docked)
            {
                self.browser.tab = next;
            }
        }
    }

    fn float_side_tab(&mut self, tab: SideTab, context: &Context) {
        self.place_side_tab(tab, Placement::Floating(true));
        self.browser.floating_focus = Some(tab);
        context.request_repaint();
    }

    fn dock_side_tab(&mut self, tab: SideTab, context: &Context) {
        self.browser.placement.remove(&tab);
        self.show_side_tab(tab, context);
        context.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        context.request_repaint();
    }

    fn side_panel(&mut self, ui: &mut Ui, dock: Dock, mut active: SideTab) {
        let mut command = None;
        egui::Panel::bottom(("browser-tabs", dock))
            .resizable(false)
            .frame(bar_frame(ui, 2, 2))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(1.0, 1.0);
                ui.spacing_mut().button_padding.x = 2.0;
                // Give short captions less room before resorting to a second row.
                let font = egui::TextStyle::Button.resolve(ui.style());
                let tabs = SideTab::ITEMS.map(|(tab, label)| {
                    if !dock.contains(tab) || self.side_placement(tab) != Placement::Docked {
                        return None;
                    }
                    let label = if dock == Dock::Right {
                        tab.title()
                    } else {
                        label
                    };
                    let galley = ui.painter().layout_no_wrap(
                        label.into(),
                        font.clone(),
                        ui.visuals().text_color(),
                    );
                    let padding = 2.0 * ui.spacing().button_padding.x;
                    Some((tab, label, (galley.size().x + padding).ceil()))
                });
                let tabs = tabs.into_iter().flatten();
                let count = tabs.clone().count();
                if count == 0 {
                    return;
                }
                let available = ui.available_width().floor();
                let required = tabs.clone().map(|t| t.2).sum::<f32>() + (count - 1) as f32;
                let spare = ((available - required) / count as f32).floor();
                let capacity = (available / 62.0).floor().max(1.0) as usize;
                let columns = count.div_ceil(count.div_ceil(capacity));
                let wrapped_width = ((available + 1.0) / columns as f32).floor() - 1.0;
                ui.horizontal_wrapped(|ui| {
                    for (tab, label, minimum) in tabs {
                        let width = if spare >= 0.0 {
                            minimum + spare
                        } else {
                            wrapped_width
                        };
                        let response = theme::dock_tab(ui, label, active == tab, width)
                            .on_hover_text(tab.title());
                        if response.clicked() {
                            active = tab;
                            self.select_docked_tab(tab);
                        }
                        response.context_menu(|ui| {
                            command = self.side_panel_menu(ui, tab).map(|action| (tab, action));
                        });
                        if tab == active {
                            if dock == Dock::Right {
                                self.browser.viewer_focus = Some(response.id);
                            } else {
                                self.browser.tab_focus = Some(response.id);
                            }
                        }
                    }
                });
            });
        let tab = active;
        let title_command =
            self.side_panel_title(ui, tab, Placement::Docked, dock == Dock::Combined);
        if let Some((tab, action)) = command.or(title_command.map(|action| (tab, action))) {
            self.apply_side_panel_action(tab, action, ui.ctx());
        } else {
            self.side_tab_content(ui, tab);
        }
    }

    fn side_panel_title(
        &self,
        ui: &mut Ui,
        tab: SideTab,
        placement: Placement,
        combined: bool,
    ) -> Option<PanelAction> {
        let mut action = None;
        let dark = ui.visuals().dark_mode;
        let title_fill = if dark {
            ui.visuals().widgets.open.weak_bg_fill
        } else {
            let active = ui.input(|input| input.focused)
                && (matches!(placement, Placement::Floating(_))
                    || ui
                        .memory(|memory| memory.focused())
                        .and_then(|id| ui.ctx().read_response(id))
                        .is_some_and(|response| ui.max_rect().contains(response.rect.center())));
            let rect = egui::Rect::from_min_size(
                ui.cursor().min,
                egui::vec2(ui.available_width(), ui.spacing().interact_size.y + 2.0),
            );
            theme::caption(ui, rect, active);
            egui::Color32::TRANSPARENT
        };
        let title_text = match self.shortcut_label(ui.ctx(), Action::ShowSide(tab)) {
            Some(shortcut) => format!("{} ({shortcut})", tab.title()),
            None => tab.title().to_owned(),
        };
        let (button, hint, toggle) = if placement == Placement::Docked {
            ("Float", "Open in Separate Window", PanelAction::Float)
        } else {
            ("Dock", "Return to the side panel", PanelAction::Dock)
        };
        bar_frame(ui, 4, 1).fill(title_fill).show(ui, |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                egui::Layout::right_to_left(Align::Center),
                |ui| {
                    if !matches!(placement, Placement::Floating(_)) {
                        let (hint, close) = if placement == Placement::AutoHide {
                            ("Collapse panel", PanelAction::Collapse)
                        } else if combined {
                            ("Hide side panel", PanelAction::HideSidebar)
                        } else {
                            ("Hide this tab", PanelAction::Hide)
                        };
                        let (_, response) =
                            ui.allocate_exact_size(egui::vec2(18.0, 17.0), Sense::click());
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), hint)
                        });
                        theme::paint_close_button(ui, &response);
                        if response.on_hover_text(hint).clicked() {
                            action = Some(close);
                        }
                    }
                    if ui
                        .add(egui::Button::new(button).small().frame_when_inactive(false))
                        .on_hover_text(hint)
                        .clicked()
                    {
                        action = Some(toggle);
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                        egui::Layout::left_to_right(Align::Center),
                        |ui| {
                            let title = ui.interact(
                                ui.max_rect(),
                                ui.scope_id().with("panel-title"),
                                Sense::CLICK,
                            );
                            ui.add(
                                egui::Label::new(RichText::new(title_text).strong())
                                    .truncate()
                                    .selectable(false),
                            );
                            if title.double_clicked() {
                                action = Some(toggle);
                            }
                            title.context_menu(|ui| action = self.side_panel_menu(ui, tab));
                        },
                    );
                },
            );
        });
        action
    }

    fn side_panel_menu(&self, ui: &mut Ui, tab: SideTab) -> Option<PanelAction> {
        let placement = self.side_placement(tab);
        let mut action = None;
        for (label, checked, choice) in [
            (
                "Floating",
                placement == Placement::Floating(true),
                PanelAction::Float,
            ),
            ("Docking", placement == Placement::Docked, PanelAction::Dock),
            (
                "Auto Hide",
                placement == Placement::AutoHide,
                PanelAction::AutoHide,
            ),
        ] {
            if ui.radio(checked, label).clicked() {
                action = Some(choice);
                ui.close();
            }
        }
        if ui.button("Hide").clicked() {
            action = Some(PanelAction::Hide);
            ui.close();
        }
        ui.separator();
        let commands: &[(&str, PanelAction)] = match tab {
            SideTab::Objects => &[
                ("Refresh", PanelAction::RefreshObjects),
                ("Filter…", PanelAction::FilterObjects),
            ],
            SideTab::Files => &[
                ("Open Folder…", PanelAction::ChooseFolder),
                ("Parent Folder", PanelAction::ParentFolder),
                ("Refresh", PanelAction::RefreshFolder),
            ],
            SideTab::OpenFiles => &[
                (
                    "New Worksheet",
                    PanelAction::Worksheet(crate::ui::Action::New),
                ),
                ("Open…", PanelAction::Worksheet(crate::ui::Action::Open)),
            ],
            SideTab::Viewer | SideTab::Properties => &[
                ("Refresh Object", PanelAction::RefreshDetails),
                ("Copy Object Name", PanelAction::CopyObjectName),
            ],
            SideTab::Outline => &[
                (
                    "Expand Top Level",
                    PanelAction::Outline(outline::Expansion::TopLevel),
                ),
                ("Expand All", PanelAction::Outline(outline::Expansion::All)),
                (
                    "Collapse All",
                    PanelAction::Outline(outline::Expansion::Collapsed),
                ),
            ],
        };
        let ready = self.session.connection.is_some() && self.job.is_none();
        for &(label, command) in commands {
            let enabled = match command {
                PanelAction::RefreshObjects => ready,
                PanelAction::RefreshDetails => ready && self.browser.details.is_some(),
                PanelAction::CopyObjectName => self.browser.details.is_some(),
                PanelAction::ParentFolder => self
                    .browser
                    .folder
                    .as_deref()
                    .and_then(std::path::Path::parent)
                    .is_some(),
                PanelAction::RefreshFolder => self.browser.folder.is_some(),
                _ => true,
            };
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                action = Some(command);
                ui.close();
            }
        }
        ui.separator();
        ui.menu_button("Panels", |ui| {
            for (tab, _) in SideTab::ITEMS {
                if ui.button(tab.title()).clicked() {
                    action = Some(PanelAction::Show(tab));
                    ui.close();
                }
            }
        });
        action
    }

    fn apply_side_panel_action(&mut self, tab: SideTab, action: PanelAction, context: &Context) {
        if matches!(
            action,
            PanelAction::RefreshObjects
                | PanelAction::FilterObjects
                | PanelAction::ChooseFolder
                | PanelAction::ParentFolder
                | PanelAction::RefreshFolder
                | PanelAction::RefreshDetails
                | PanelAction::Outline(_)
        ) {
            self.show_side_tab(tab, context);
        }
        match action {
            PanelAction::Float => self.float_side_tab(tab, context),
            PanelAction::Dock => self.dock_side_tab(tab, context),
            PanelAction::AutoHide => self.place_side_tab(tab, Placement::AutoHide),
            PanelAction::Hide => {
                let placement = if matches!(self.side_placement(tab), Placement::Floating(_)) {
                    Placement::Floating(false)
                } else {
                    Placement::Hidden
                };
                self.place_side_tab(tab, placement);
            }
            PanelAction::HideSidebar => {
                self.show_browser = false;
                self.browser.auto_hide_open = None;
            }
            PanelAction::Collapse => self.browser.auto_hide_open = None,
            PanelAction::Show(target) => self.show_side_tab(target, context),
            PanelAction::RefreshObjects => self.refresh_objects(),
            PanelAction::FilterObjects => {
                self.browser.focus_object_filter = true;
            }
            PanelAction::ChooseFolder => {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    self.load_browser_folder(folder, context);
                }
            }
            PanelAction::ParentFolder => {
                if let Some(parent) = self
                    .browser
                    .folder
                    .as_deref()
                    .and_then(std::path::Path::parent)
                {
                    self.load_browser_folder(parent.to_path_buf(), context);
                }
            }
            PanelAction::RefreshFolder => {
                if let Some(folder) = self.browser.folder.clone() {
                    self.load_browser_folder(folder, context);
                }
            }
            PanelAction::Worksheet(action) => self.action(action, context),
            PanelAction::RefreshDetails => {
                if let Some(details) = &self.browser.details {
                    self.object_action(super::ObjectAction::Describe(details.object.clone(), tab));
                }
            }
            PanelAction::CopyObjectName => {
                if let Some(details) = &self.browser.details {
                    context.copy_text(details.object.identifier());
                }
            }
            PanelAction::Outline(expansion) => self
                .browser
                .outline
                .set_expansion(&self.documents[self.active], expansion),
        }
        context.request_repaint();
    }

    pub(in crate::ui) fn auto_hide_strip(&mut self, ui: &mut Ui) -> Option<egui::Rect> {
        if !SideTab::ITEMS
            .into_iter()
            .any(|(tab, _)| self.side_placement(tab) == Placement::AutoHide)
        {
            return None;
        }
        let mut command = None;
        let mut hovered = None;
        let mut clicked = None;
        let strip = egui::Panel::left("auto-hide-panels")
            .resizable(false)
            .exact_size(28.0)
            .frame(bar_frame(ui, 2, 3))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (tab, _) in SideTab::ITEMS {
                        if self.side_placement(tab) != Placement::AutoHide {
                            continue;
                        }
                        let open = self.browser.auto_hide_open == Some(tab);
                        let response = auto_hide_tab(ui, tab.title(), open);
                        if response.clicked() {
                            clicked = Some(tab);
                        }
                        if response.hovered() {
                            hovered = Some(tab);
                        }
                        response.context_menu(|ui| {
                            command = self.side_panel_menu(ui, tab).map(|action| (tab, action));
                        });
                    }
                });
            });
        let hover_id = egui::Id::unique("auto-hide-panel-hover");
        let previous_hover = ui.data_mut(|data| {
            let previous = data.get_temp::<Option<SideTab>>(hover_id).flatten();
            data.insert_temp(hover_id, hovered);
            previous
        });
        if let Some((tab, action)) = command {
            self.apply_side_panel_action(tab, action, ui.ctx());
        } else if let Some(tab) = clicked {
            self.show_side_tab(tab, ui.ctx());
        } else if !self.dialog_open()
            && !egui::Popup::is_any_open(ui.ctx())
            && hovered != previous_hover
            && let Some(tab) = hovered
        {
            self.browser.auto_hide_open = Some(tab);
        }
        Some(strip.response.rect)
    }

    pub(in crate::ui) fn show_auto_hide_panel(
        &mut self,
        context: &Context,
        strip: Option<egui::Rect>,
    ) {
        let (Some(tab), Some(strip)) = (self.browser.auto_hide_open, strip) else {
            return;
        };
        let left_top = strip.right_top();
        let bounds = egui::Rect::from_min_max(
            left_top,
            egui::pos2(
                (left_top.x + 302.0).min(context.content_rect().right()),
                strip.bottom(),
            ),
        );
        let area_id = egui::Id::unique("auto-hide-panel-content");
        let dialog = self.dialog_open();
        let area = egui::Area::new(area_id)
            .fixed_pos(left_top)
            .constrain(false)
            .order(egui::Order::Middle)
            .fade_in(false)
            .show(context, |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(bounds));
                let frame = Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(ui.visuals().widgets.inactive.bg_stroke);
                frame
                    .show(ui, |ui| {
                        ui.set_width((bounds.width() - 2.0).max(0.0));
                        ui.set_height((bounds.height() - 2.0).max(0.0));
                        ui.add_enabled_ui(!dialog, |ui| {
                            let action = self.side_panel_title(ui, tab, Placement::AutoHide, false);
                            if action.is_none() {
                                self.side_tab_content(ui, tab);
                            }
                            action
                        })
                        .inner
                    })
                    .inner
            });
        if let Some(action) = area.inner {
            self.apply_side_panel_action(tab, action, context);
        } else if !dialog
            && !egui::Popup::is_any_open(context)
            && context.input(|input| {
                input.pointer.any_pressed()
                    && input.pointer.interact_pos().is_some_and(|position| {
                        !strip.contains(position) && !area.response.rect.contains(position)
                    })
            })
        {
            self.browser.auto_hide_open = None;
            context.request_repaint();
        }
    }

    pub(in crate::ui) fn show_floating_side_tabs(&mut self, context: &Context) {
        for (tab, _) in SideTab::ITEMS {
            if self.side_placement(tab) != Placement::Floating(true) {
                continue;
            }
            let focus = self.browser.floating_focus == Some(tab);
            if focus {
                self.browser.floating_focus = None;
            }
            let builder = ViewportBuilder::default()
                .with_title(tab.title())
                .with_inner_size([
                    if tab == SideTab::OpenFiles {
                        620.0
                    } else {
                        440.0
                    },
                    440.0,
                ])
                .with_min_inner_size([290.0, 180.0]);
            let modal_before = self.dialog_open();
            let action = context.show_viewport_immediate(tab.viewport(), builder, |ui, class| {
                if class == ViewportClass::EmbeddedWindow {
                    return self.floating_side_tab(ui, tab, focus, modal_before);
                }
                if ui.input(|input| input.viewport().close_requested()) {
                    return Some(PanelAction::Hide);
                }
                if focus {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
                }
                CentralPanel::default()
                    .frame(Frame::new().fill(ui.visuals().extreme_bg_color))
                    .show(ui, |ui| {
                        self.floating_side_tab(ui, tab, focus, modal_before)
                    })
                    .inner
            });
            if let Some(action) = action {
                self.apply_side_panel_action(tab, action, context);
            }
            if !modal_before && self.dialog_open() {
                context.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
            }
        }
    }

    fn floating_side_tab(
        &mut self,
        ui: &mut Ui,
        tab: SideTab,
        focus: bool,
        modal_open: bool,
    ) -> Option<PanelAction> {
        if !modal_open
            && ui.input_mut(|input| {
                editor::consume_exact_key(input, Modifiers::ALT, tab.shortcut())
                    || (cfg!(target_os = "macos")
                        && editor::consume_exact_key(input, Modifiers::MAC_CMD, Key::W))
            })
        {
            return Some(PanelAction::Hide);
        }
        if focus && tab == SideTab::OpenFiles {
            open_files::focus(ui.ctx());
        }
        ui.add_enabled_ui(!modal_open, |ui| {
            let action = self.side_panel_title(ui, tab, Placement::Floating(true), false);
            if action.is_none() {
                self.side_tab_content(ui, tab);
            }
            action
        })
        .inner
    }
}

fn auto_hide_tab(ui: &mut Ui, title: &str, open: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        title.to_owned(),
        egui::TextStyle::Button.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(24.0, galley.size().x + 16.0), Sense::click());
    let style = ui.style().interact_selectable(&response, open);
    ui.painter().rect(
        rect,
        0,
        style.bg_fill,
        style.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let origin = rect.center() + egui::vec2(-galley.size().y / 2.0, galley.size().x / 2.0);
    ui.painter().add(
        egui::epaint::TextShape::new(origin, galley, style.text_color())
            .with_angle(-std::f32::consts::FRAC_PI_2),
    );
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, ui.is_enabled(), open, title));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_docks_resize_preserve_selection_and_participate_in_focus_cycle() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.preferences.settings.classic_layout = true;
        app.present_side_tab(SideTab::Outline);
        app.present_side_tab(SideTab::Properties);
        let render = |app: &mut App, width| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 610.0),
                )),
                ..Default::default()
            };
            let mut output = context.run_ui(raw, |ui| app.desktop(ui));
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for dark in [false, true] {
            theme::apply_style(&context, dark);
            render(&mut app, 1080.0);
            let labels = render(&mut app, 1080.0);
            let results = app.results_rect.unwrap();
            assert!(app.browser_rect.unwrap().right() <= results.left() + 1.0);
            assert!(
                app.viewer_rect.unwrap().left() >= results.right() - 1.0,
                "Results {results:?}, viewer {:?}",
                app.viewer_rect
            );
            assert!(results.width() >= 475.0);
            for label in [
                ">> EOF <<",
                "Sel: Stream",
                "UTF-8",
                "Query Result",
                "Statistics",
                "Explain Plan",
                "Output",
                "History",
                "Bind Variables",
                "Find in Files",
            ] {
                assert!(labels.iter().any(|text| text == label), "Missing {label}");
            }
            assert_eq!(app.active_docked_tab(Dock::Left), Some(SideTab::Outline));
            assert_eq!(
                app.active_docked_tab(Dock::Right),
                Some(SideTab::Properties)
            );
            app.document().focus_editor(&context);
            app.cycle_focus(&context, true);
            assert_eq!(context.memory(|m| m.focused()), app.browser.tab_focus);
            app.cycle_focus(&context, true);
            assert_eq!(context.memory(|m| m.focused()), app.browser.viewer_focus);
            let labels = render(&mut app, 740.0);
            assert!(app.viewer_rect.is_none() && app.browser.viewer_focus.is_none());
            assert!(labels.iter().any(|s| s.starts_with("Properties (")));
            assert_eq!(
                app.active_docked_tab(Dock::Combined),
                Some(SideTab::Properties)
            );
        }
        app.apply_side_panel_action(SideTab::Properties, PanelAction::Hide, &context);
        assert_eq!(app.active_docked_tab(Dock::Right), Some(SideTab::Viewer));
        app.apply_side_panel_action(SideTab::Viewer, PanelAction::AutoHide, &context);
        render(&mut app, 1080.0);
        assert!(app.viewer_rect.is_none());
        assert_eq!(app.active_docked_tab(Dock::Left), Some(SideTab::Outline));
    }

    #[test]
    fn hiding_and_auto_hiding_a_panel_preserve_the_other_panels_and_its_filter() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.browser.filter = "ORDER".into();
        app.float_side_tab(SideTab::OpenFiles, &context);
        app.apply_side_panel_action(SideTab::Objects, PanelAction::Hide, &context);
        assert_eq!(app.side_placement(SideTab::Objects), Placement::Hidden);
        assert_eq!(app.browser.tab.title(), SideTab::Viewer.title());
        assert!(app.show_browser);

        app.open_side_tab(SideTab::Objects, &context);
        assert_eq!(app.side_placement(SideTab::Objects), Placement::Docked);
        app.apply_side_panel_action(SideTab::Objects, PanelAction::AutoHide, &context);
        app.open_side_tab(SideTab::Objects, &context);
        assert_eq!(app.browser.auto_hide_open, Some(SideTab::Objects));
        assert_eq!(app.browser.tab.title(), SideTab::Viewer.title());
        app.open_side_tab(SideTab::Objects, &context);
        assert_eq!(app.browser.auto_hide_open, None);
        assert_eq!(app.side_placement(SideTab::Objects), Placement::AutoHide);
        assert_eq!(
            app.side_placement(SideTab::OpenFiles),
            Placement::Floating(true)
        );
        assert_eq!(app.browser.filter, "ORDER");
    }

    #[test]
    fn closing_one_floating_panel_keeps_its_placement_and_leaves_the_others_open() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.browser.filter = "ORDER".into();
        app.float_side_tab(SideTab::Objects, &context);
        app.float_side_tab(SideTab::OpenFiles, &context);
        assert_ne!(app.browser.tab.title(), SideTab::Objects.title());

        app.open_side_tab(SideTab::Objects, &context);
        assert_eq!(
            app.side_placement(SideTab::Objects),
            Placement::Floating(false)
        );
        assert_eq!(
            app.side_placement(SideTab::OpenFiles),
            Placement::Floating(true)
        );

        app.open_side_tab(SideTab::Objects, &context);
        assert_eq!(
            app.side_placement(SideTab::Objects),
            Placement::Floating(true)
        );
        assert_eq!(app.browser.filter, "ORDER");

        app.dock_side_tab(SideTab::Objects, &context);
        assert_eq!(app.browser.tab.title(), SideTab::Objects.title());
        assert_eq!(app.side_placement(SideTab::Objects), Placement::Docked);
        assert_eq!(
            app.side_placement(SideTab::OpenFiles),
            Placement::Floating(true)
        );
    }
}
