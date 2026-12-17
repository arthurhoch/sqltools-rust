use std::{fs, path::PathBuf, sync::Arc};

use eframe::egui::{
    self, Color32, ColorImage, Context, FontData, FontDefinitions, FontFamily, FontId, IconData,
    Pos2, Rect, Stroke, TextureHandle, TextureOptions, Ui, vec2,
};
use image::ImageFormat;

// SQLTools 2.0 uses separate palettes for Windows lists, checked toolbar
// buttons and the worksheet. These are the light Windows system colours.
pub(super) const HIGHLIGHT: Color32 = Color32::from_rgb(0, 120, 215);
pub(super) const CONTROL: Color32 = Color32::from_gray(240);
pub(super) const CHECKED: Color32 = Color32::from_rgb(204, 232, 255);
pub(super) const STRIPE: Color32 = Color32::from_gray(247);
pub(super) const SQL_BOLD: &str = "SQLTools Bold Monospace";
pub(super) const TAB_BOLD: &str = "SQLTools Active Tab";

pub(super) fn list_selection(focused: bool) -> (Color32, Color32) {
    if focused {
        (HIGHLIGHT, Color32::WHITE)
    } else {
        (CONTROL, Color32::BLACK)
    }
}

pub(super) const LIST_ICON_SIZE: f32 = 16.0;

pub(super) fn list_button(
    ui: &mut Ui,
    icon: Option<egui::Image<'static>>,
    title: &str,
    selected: bool,
    size: egui::Vec2,
) -> egui::Response {
    let focused = ui.memory(|memory| memory.has_focus(ui.next_auto_id()));
    let classic = selected && !ui.visuals().dark_mode;
    let (fill, ink) = list_selection(focused);
    let mut text = egui::RichText::new(title);
    if classic {
        text = text.color(ink);
    }
    // The file toolbar ships 19px images, while the object strip uses 16px.
    // Both must fit the size reserved by the virtual list.
    let icon = icon.map(|image| image.fit_to_exact_size(egui::Vec2::splat(LIST_ICON_SIZE)));
    let mut button = egui::Button::opt_image_and_text(icon, Some(text.into()))
        .right_text(())
        .selected(selected)
        .frame_when_inactive(selected)
        .min_size(size)
        .truncate();
    if classic {
        button = button.fill(fill).stroke(Stroke::NONE);
    }
    let response = ui.add(button);
    if response.clicked() {
        response.request_focus();
    }
    response
}

// Preserve the original Rust button style locally, independent of dock tabs.
pub(super) fn result_bar_style(ui: &mut Ui) {
    let style = ui.style_mut();
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(11.3));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(11.3));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(10.7));
    let visuals = &mut style.visuals;
    if !visuals.dark_mode {
        visuals.selection.bg_fill = Color32::from_rgb(167, 209, 255);
        visuals.selection.stroke = Stroke::new(2.0, Color32::from_rgb(0, 57, 122));
        visuals.widgets.inactive.bg_stroke.color = Color32::from_rgb(94, 105, 118);
        visuals.widgets.hovered.bg_stroke.color = Color32::from_rgb(36, 80, 134);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(230, 240, 253);
        visuals.widgets.hovered.bg_fill = visuals.widgets.hovered.weak_bg_fill;
        visuals.widgets.active.weak_bg_fill = Color32::from_rgb(205, 226, 252);
        visuals.widgets.active.bg_fill = visuals.widgets.active.weak_bg_fill;
        visuals.widgets.active.bg_stroke = visuals.selection.stroke;
    }
}

pub(super) fn dock_tab(ui: &mut Ui, label: &str, selected: bool, width: f32) -> egui::Response {
    let mut button = egui::Button::selectable(selected, label)
        .min_size(vec2(width, 20.0))
        .truncate();
    if !ui.visuals().dark_mode && selected {
        button = button.fill(CONTROL).stroke(Stroke::NONE);
    }
    let response = ui.add(button);
    if !ui.visuals().dark_mode {
        let rect = response.rect.shrink(0.5);
        if selected {
            let edge = if response.has_focus() {
                ui.visuals().selection.stroke.color
            } else {
                Color32::from_gray(70)
            };
            ui.painter().add(egui::Shape::line(
                vec![
                    rect.left_top(),
                    rect.left_bottom(),
                    rect.right_bottom(),
                    rect.right_top(),
                ],
                Stroke::new(1.0, edge),
            ));
        } else {
            ui.painter()
                .hline(rect.x_range(), rect.top(), ui.visuals().window_stroke);
        }
    }
    response
}

pub(super) fn caption(ui: &Ui, rect: Rect, active: bool) {
    let (top, bottom) = if active {
        (
            Color32::from_rgb(153, 180, 209),
            Color32::from_rgb(185, 209, 234),
        )
    } else {
        (
            Color32::from_rgb(191, 205, 219),
            Color32::from_rgb(215, 228, 242),
        )
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    ui.painter().add(mesh);
}

pub(crate) fn window_icon() -> Option<IconData> {
    let image = bitmap(
        include_bytes!("../../assets/SQLToolsMainFrame.ico"),
        ImageFormat::Ico,
    )?;
    let (width, height) = image.dimensions();
    Some(IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

fn bitmap(data: &[u8], format: ImageFormat) -> Option<image::RgbaImage> {
    image::load_from_memory_with_format(data, format)
        .ok()
        .map(|image| image.to_rgba8())
}

pub(super) const GRID_FONT: &str = "SQLTools Grid";

pub(super) fn grid_font() -> FontId {
    FontId::new(11.0, FontFamily::Name(GRID_FONT.into()))
}

pub(super) fn sidebar_spacing(ui: &mut Ui) {
    panel_scrollbars(ui);
    let style = ui.style_mut();
    let scroll = &mut style.spacing.scroll;
    scroll.bar_width = 10.0;
    scroll.bar_inner_margin = 5.0;
    scroll.bar_outer_margin = 3.0;
    if !style.visuals.dark_mode {
        style.visuals.widgets.inactive.fg_stroke.color = Color32::from_gray(128);
    }
}

pub(super) fn panel_scrollbars(ui: &mut Ui) {
    // Reserve the hit target and a gap on both sides, even when hovering.
    let style = ui.style_mut();
    style.spacing.scroll = egui::style::ScrollStyle {
        bar_width: 8.0,
        bar_inner_margin: 4.0,
        bar_outer_margin: 4.0,
        handle_min_length: 24.0,
        foreground_color: true,
        ..egui::style::ScrollStyle::solid()
    };
    style.spacing.scroll.fade.strength = 0.0;
    // egui uses the inactive foreground for the resting scroll handle.
    style.visuals.widgets.inactive.fg_stroke.color = if style.visuals.dark_mode {
        Color32::from_gray(185)
    } else {
        Color32::from_gray(105)
    };
}

pub(super) fn paint_close_button(ui: &Ui, response: &egui::Response) {
    let center = response.rect.center();
    let rect = Rect::from_center_size(center, vec2(13.0, 13.0));
    let fill = if response.is_pointer_button_down_on() {
        Color32::from_rgb(147, 39, 47)
    } else if response.hovered() {
        Color32::from_rgb(218, 54, 64)
    } else {
        Color32::from_rgb(183, 66, 76)
    };
    ui.painter().rect_filled(rect, 0, fill);
    for offset in [vec2(3.0, 3.0), vec2(3.0, -3.0)] {
        ui.painter().line_segment(
            [center - offset, center + offset],
            Stroke::new(1.3, Color32::WHITE),
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            0,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
}

pub(super) fn load_fonts(context: &Context) {
    let mut fonts = FontDefinitions::default();
    let dirs = font_directories();
    if let Some(data) = load_font(
        &dirs,
        &[
            "Courier New.ttf",
            "cour.ttf",
            "courier.ttf",
            "LiberationMono-Regular.ttf",
        ],
    ) {
        install(&mut fonts, "SQLTools Courier", FontFamily::Monospace, data);
    }
    let bold = FontFamily::Name(SQL_BOLD.into());
    fonts
        .families
        .insert(bold.clone(), fonts.families[&FontFamily::Monospace].clone());
    if let Some(data) = load_font(
        &dirs,
        &[
            "courbd.ttf",
            "Courier New Bold.ttf",
            "LiberationMono-Bold.ttf",
        ],
    ) {
        install(&mut fonts, "SQLTools Courier Bold", bold, data);
    }
    if let Some(data) = load_font(
        &dirs,
        &[
            "Tahoma.ttf",
            "tahoma.ttf",
            "segoeui.ttf",
            "LiberationSans-Regular.ttf",
        ],
    ) {
        install(&mut fonts, "SQLTools Shell", FontFamily::Proportional, data);
    }
    let proportional = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let tab_bold = FontFamily::Name(TAB_BOLD.into());
    fonts
        .families
        .insert(tab_bold.clone(), proportional.clone());
    if let Some(data) = load_font(
        &dirs,
        &[
            "tahomabd.ttf",
            "Tahoma Bold.ttf",
            "segoeuib.ttf",
            "LiberationSans-Bold.ttf",
        ],
    ) {
        install(&mut fonts, "SQLTools Shell Bold", tab_bold, data);
    }
    let grid = FontFamily::Name(GRID_FONT.into());
    fonts.families.insert(grid.clone(), proportional);
    if let Some(data) = load_font(
        &dirs,
        &["Verdana.ttf", "verdana.ttf", "LiberationSans-Regular.ttf"],
    ) {
        install(&mut fonts, "SQLTools Verdana", grid, data);
    }
    for (name, normal, bold) in [
        ("Verdana", "verdana.ttf", "verdanab.ttf"),
        ("Consolas", "consola.ttf", "consolab.ttf"),
        ("Segoe UI", "segoeui.ttf", "segoeuib.ttf"),
        ("Microsoft Sans Serif", "micross.ttf", "tahomabd.ttf"),
    ] {
        for (suffix, file) in [("", normal), (" Bold", bold)] {
            if name == "Verdana" && suffix.is_empty() {
                continue;
            }
            let face = format!("Grid {name}{suffix}");
            let family = FontFamily::Name(face.clone().into());
            fonts.families.insert(
                family.clone(),
                fonts.families[&FontFamily::Proportional].clone(),
            );
            if let Some(data) = load_font(&dirs, &[file]) {
                install(&mut fonts, &face, family, data);
            }
        }
    }
    super::editor::install_tab_fonts(&mut fonts);
    context.set_fonts(fonts);
}

fn font_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path) = std::env::var_os("SQLTOOLS_FONTS_DIR") {
        dirs.push(path.into());
    }
    #[cfg(target_os = "macos")]
    dirs.push("/System/Library/Fonts/Supplemental".into());
    #[cfg(target_os = "windows")]
    if let Some(windows) = std::env::var_os("WINDIR") {
        dirs.push(PathBuf::from(windows).join("Fonts"));
    }
    #[cfg(target_os = "linux")]
    dirs.extend([
        "/usr/share/fonts/truetype/msttcorefonts".into(),
        "/usr/share/fonts/truetype/liberation2".into(),
        "/usr/share/fonts/truetype/liberation".into(),
    ]);
    dirs
}

fn load_font(dirs: &[PathBuf], names: &[&str]) -> Option<FontData> {
    dirs.iter().find_map(|directory| {
        names.iter().find_map(|name| {
            fs::read(directory.join(name))
                .ok()
                .map(FontData::from_owned)
        })
    })
}

fn install(fonts: &mut FontDefinitions, name: &str, family: FontFamily, data: FontData) {
    fonts.font_data.insert(name.into(), Arc::new(data));
    fonts
        .families
        .entry(family)
        .or_default()
        .insert(0, name.into());
}

#[derive(Clone, Copy)]
pub(super) enum Toolbar {
    File,
    Connection,
    Sql,
    Results,
}

pub(super) const NEW_FILE_ICON: usize = 0;
pub(super) const OPEN_FOLDER_ICON: usize = 1;

pub(super) enum SmallIcon {
    ParentFolder,
    Maximize,
}

impl SmallIcon {
    pub(super) fn button(self, ui: &mut Ui, enabled: bool) -> bool {
        let label = match self {
            Self::ParentFolder => "Parent folder",
            Self::Maximize => "Maximize",
        };
        let response = ui
            .add_enabled(
                enabled,
                egui::Button::new(()).small().min_size(vec2(21.0, 16.0)),
            )
            .on_hover_text(label)
            .on_disabled_hover_text(label);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
        let center = response.rect.center();
        let color = if enabled && ui.is_enabled() {
            ui.style().interact(&response).text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let stroke = Stroke::new(1.0, color);
        match self {
            Self::ParentFolder => {
                ui.painter()
                    .line_segment([center + vec2(0.0, 4.0), center - vec2(0.0, 4.0)], stroke);
                ui.painter().add(egui::Shape::line(
                    vec![
                        center + vec2(-3.5, -0.5),
                        center - vec2(0.0, 4.0),
                        center + vec2(3.5, -0.5),
                    ],
                    stroke,
                ));
            }
            Self::Maximize => {
                let frame = Rect::from_center_size(center, vec2(9.0, 8.0));
                ui.painter()
                    .rect_stroke(frame, 0.0, stroke, egui::StrokeKind::Inside);
                ui.painter().line_segment(
                    [
                        frame.left_top() + vec2(0.5, 1.5),
                        frame.right_top() + vec2(-0.5, 1.5),
                    ],
                    stroke,
                );
            }
        }
        response.clicked()
    }
}

pub(super) fn paint_sort_indicator(
    painter: &egui::Painter,
    center: Pos2,
    descending: bool,
    color: Color32,
) {
    let tip = if descending { 2.0 } else { -2.0 };
    painter.add(egui::Shape::line(
        vec![
            center + vec2(-3.0, -tip),
            center + vec2(0.0, tip),
            center + vec2(3.0, -tip),
        ],
        Stroke::new(1.0, color),
    ));
}

pub(super) struct Icons {
    file: Option<Strip>,
    connection: Option<Strip>,
    sql: Option<Strip>,
    results: Option<Strip>,
    objects: Option<Strip>,
}

struct Strip {
    texture: TextureHandle,
    dark_texture: TextureHandle,
    disabled_texture: TextureHandle,
    count: usize,
    size: f32,
    uv_step: f32,
}

impl Icons {
    pub(super) fn new(context: &Context) -> Self {
        Self {
            file: strip(
                context,
                "legacy-file-toolbar",
                include_bytes!("../../assets/FileToolbar.bmp"),
                19,
                [192, 192, 192],
            ),
            connection: strip(
                context,
                "legacy-connection-toolbar",
                include_bytes!("../../assets/ConnectToolbar.bmp"),
                19,
                [192, 192, 192],
            ),
            sql: strip(
                context,
                "legacy-sql-toolbar",
                include_bytes!("../../assets/SqlToolbar.bmp"),
                19,
                [192, 192, 192],
            ),
            results: strip(
                context,
                "legacy-results-toolbar",
                include_bytes!("../../assets/BookletToolbar.bmp"),
                16,
                [192, 192, 192],
            ),
            objects: strip(
                context,
                "legacy-object-icons",
                include_bytes!("../../assets/db_obj_list.bmp"),
                16,
                [0, 255, 0],
            ),
        }
    }

    pub(super) fn button(
        &self,
        ui: &mut Ui,
        toolbar: Toolbar,
        index: usize,
        hint: &str,
        enabled: bool,
    ) -> bool {
        let icon = self.toolbar(toolbar).and_then(|strip| {
            strip.image(index, ui.visuals().dark_mode, enabled && ui.is_enabled())
        });
        let button = if let Some(icon) = icon {
            egui::Button::new(icon)
                .frame_when_inactive(false)
                .min_size(vec2(26.0, 26.0))
        } else {
            egui::Button::new(hint).frame_when_inactive(false)
        };
        let response = ui
            .add_enabled(enabled, button)
            .on_hover_text(hint)
            .on_disabled_hover_text(hint);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, hint));
        if response.has_focus() {
            ui.painter().rect_stroke(
                response.rect.shrink(1.0),
                0.0,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        response.clicked()
    }

    pub(super) fn result_tool(
        &self,
        ui: &mut Ui,
        index: usize,
        hint: &str,
        enabled: bool,
        selected: bool,
    ) -> bool {
        let icon = self.results.as_ref().and_then(|strip| {
            strip.image(index, ui.visuals().dark_mode, enabled && ui.is_enabled())
        });
        let button = match icon {
            Some(icon) => egui::Button::new(icon),
            None => egui::Button::new(hint),
        };
        let response = ui
            .add_enabled(
                enabled,
                button
                    .frame_when_inactive(selected)
                    .selected(selected)
                    .min_size(vec2(20.0, 20.0)),
            )
            .on_hover_text(hint)
            .on_disabled_hover_text(hint);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, hint)
        });
        response.clicked()
    }

    pub(super) fn image(
        &self,
        toolbar: Toolbar,
        index: usize,
        dark: bool,
    ) -> Option<egui::Image<'static>> {
        self.toolbar(toolbar)?.image(index, dark, true)
    }

    fn toolbar(&self, toolbar: Toolbar) -> Option<&Strip> {
        match toolbar {
            Toolbar::File => &self.file,
            Toolbar::Connection => &self.connection,
            Toolbar::Sql => &self.sql,
            Toolbar::Results => &self.results,
        }
        .as_ref()
    }

    pub(super) fn object(&self, kind: &str, dark: bool) -> Option<egui::Image<'static>> {
        let index = match kind {
            "FUNCTION" => 0,
            "PROCEDURE" => 1,
            "PACKAGE" => 2,
            "PACKAGE BODY" => 3,
            "TRIGGER" => 4,
            "VIEW" => 5,
            "TABLE" | "TABLE PARTITION" | "TABLE SUBPARTITION" => 6,
            "SEQUENCE" => 7,
            "SYNONYM" => 8,
            "USER" | "ROLE" => 9,
            "CLUSTER" => 10,
            "DATABASE LINK" => 11,
            "MATERIALIZED VIEW" => 12,
            "MATERIALIZED VIEW LOG" => 13,
            "TYPE" => 14,
            "TYPE BODY" => 15,
            "INDEX" | "INDEX PARTITION" | "INDEX SUBPARTITION" => 16,
            "CONSTRAINT" => 17,
            "RECYCLE BIN" => 21,
            "INVALID" => 22,
            "JAVA SOURCE" | "JAVA CLASS" | "JAVA RESOURCE" => 23,
            _ => return None,
        };
        self.objects.as_ref()?.image(index, dark, true)
    }
}

impl Strip {
    fn image(&self, index: usize, dark: bool, enabled: bool) -> Option<egui::Image<'static>> {
        if index >= self.count {
            return None;
        }
        let uv = Rect::from_min_max(
            Pos2::new(index as f32 * self.uv_step, 0.0),
            Pos2::new((index + 1) as f32 * self.uv_step, 1.0),
        );
        let texture = if dark {
            &self.dark_texture
        } else if !enabled {
            &self.disabled_texture
        } else {
            &self.texture
        };
        Some(egui::Image::new((texture.id(), vec2(self.size, self.size))).uv(uv))
    }
}

fn strip(
    context: &Context,
    name: &str,
    bytes: &[u8],
    size: usize,
    transparent: [u8; 3],
) -> Option<Strip> {
    let mut image = bitmap(bytes, ImageFormat::Bmp)?;
    let width = image.width() as usize;
    let height = image.height() as usize;
    if height != size || width < size {
        return None;
    }
    for pixel in image.pixels_mut() {
        if pixel.0[..3] == transparent {
            pixel.0[3] = 0;
        }
    }
    let texture = context.load_texture(
        name,
        ColorImage::from_rgba_unmultiplied([width, height], image.as_raw()),
        TextureOptions::NEAREST,
    );
    let mut disabled = image.clone();
    for (pixel, muted) in image.pixels_mut().zip(disabled.pixels_mut()) {
        if pixel[3] == 0 {
            continue;
        }
        let [red, green, blue, _] = pixel.0.map(u32::from);
        let brightness = (2126 * red + 7152 * green + 722 * blue) / 10000;
        muted.0[..3].fill((60 + brightness / 2) as u8);
        let lift = 138_u32.saturating_sub(brightness);
        for channel in &mut pixel.0[..3] {
            *channel = (u32::from(*channel) + lift).min(255) as u8;
        }
    }
    let dark_texture = context.load_texture(
        format!("{name}-dark"),
        ColorImage::from_rgba_unmultiplied([width, height], image.as_raw()),
        TextureOptions::NEAREST,
    );
    Some(Strip {
        texture,
        dark_texture,
        disabled_texture: context.load_texture(
            format!("{name}-disabled"),
            ColorImage::from_rgba_unmultiplied([width, height], disabled.as_raw()),
            TextureOptions::NEAREST,
        ),
        count: width / size,
        size: size as f32,
        uv_step: size as f32 / width as f32,
    })
}

pub(super) fn apply_style(context: &Context, dark: bool) {
    use Color32 as C;
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    if !dark {
        // Keep small Courier and Tahoma strokes on physical pixels. Boost
        // contrast in the glyph atlas once, without overpainting each line.
        visuals.text_options.subpixel_binning = false;
        visuals.text_options.color_transfer_function =
            egui::epaint::FontColorTransferFunction::Gamma(0.68);
        visuals.panel_fill = CONTROL;
        visuals.window_fill = CONTROL;
        visuals.extreme_bg_color = C::WHITE;
        visuals.faint_bg_color = STRIPE;
        visuals.override_text_color = Some(C::BLACK);
        visuals.selection.bg_fill = CHECKED;
        visuals.text_cursor.stroke = Stroke::new(1.0, C::BLACK);
        visuals.window_stroke.color = C::from_gray(160);
    }
    let (field, ink, hint, border, hover_border, focus, hover_fill, active_fill) = if dark {
        (
            C::from_rgb(28, 31, 36),
            C::from_gray(240),
            C::from_rgb(176, 183, 194),
            C::from_rgb(153, 163, 176),
            C::from_rgb(200, 214, 231),
            C::from_rgb(165, 206, 255),
            C::from_rgb(39, 56, 77),
            C::from_rgb(45, 69, 100),
        )
    } else {
        (
            C::WHITE,
            C::from_gray(24),
            C::from_rgb(78, 86, 96),
            C::from_gray(118),
            C::from_rgb(0, 102, 178),
            C::from_rgb(0, 91, 158),
            C::from_rgb(229, 243, 255),
            CHECKED,
        )
    };
    visuals.text_edit_bg_color = Some(field);
    visuals.weak_text_color = Some(hint);
    visuals.disabled_alpha = 0.68;
    if dark {
        visuals.selection.bg_fill = C::from_rgb(42, 67, 100);
    }
    visuals.selection.stroke = egui::Stroke::new(2.0, focus);
    let widgets = &mut visuals.widgets;
    widgets.inactive.bg_fill = field;
    widgets.inactive.bg_stroke = egui::Stroke::new(1.0, border);
    widgets.hovered.bg_fill = hover_fill;
    widgets.hovered.weak_bg_fill = hover_fill;
    widgets.hovered.bg_stroke = egui::Stroke::new(1.0, hover_border);
    widgets.active.bg_fill = active_fill;
    widgets.active.weak_bg_fill = active_fill;
    widgets.active.bg_stroke = visuals.selection.stroke;
    widgets.open.bg_stroke = visuals.selection.stroke;
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.fg_stroke = egui::Stroke::new(1.6, ink);
    }
    for state in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.noninteractive,
    ] {
        state.corner_radius = egui::CornerRadius::ZERO;
    }
    visuals.window_corner_radius = egui::CornerRadius::same(2);
    let theme = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    context.set_theme(theme);
    context.set_visuals_of(theme, visuals);
    context.style_mut_of(theme, |style| {
        style.spacing.item_spacing = egui::vec2(4.0, 3.0);
        style.spacing.interact_size.y = 17.0;
        style.spacing.button_padding = egui::vec2(5.0, 2.0);
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(11.0));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color32) -> f32 {
        let [r, g, b] = [color.r(), color.g(), color.b()].map(|value| {
            let value = f32::from(value) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast(left: Color32, right: Color32) -> f32 {
        let (left, right) = (luminance(left), luminance(right));
        (left.max(right) + 0.05) / (left.min(right) + 0.05)
    }

    #[test]
    fn result_buttons_keep_their_own_selection_when_list_colours_change() {
        let context = Context::default();
        apply_style(&context, false);
        let mut frame = context.run_ui(egui::RawInput::default(), |ui| {
            let id = ui.next_auto_id();
            ui.memory_mut(|memory| memory.request_focus(id));
            let response = list_button(ui, None, "Orders", true, vec2(130.0, 18.0));
            assert!(response.has_focus());
            list_button(ui, None, "Inactive", true, vec2(130.0, 18.0));
            ui.horizontal(|ui| {
                result_bar_style(ui);
                ui.add(egui::Button::selectable(true, "Results"));
            });
            assert_eq!(ui.visuals().selection.bg_fill, CHECKED);
        });
        frame.textures_delta.clear();
        let painted = |fill| {
            frame
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == fill))
        };
        assert!(painted(Color32::from_rgb(0, 120, 215)));
        assert!(painted(Color32::from_rgb(167, 209, 255)));
        assert!(painted(Color32::from_gray(240)));
        assert!(frame.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Orders"
                && text.galley.job.sections[0].format.color == Color32::WHITE)
        }));
    }

    #[test]
    fn input_text_checkbox_marks_and_focus_have_contrast_in_both_themes() {
        let context = Context::default();
        for dark in [false, true] {
            apply_style(&context, dark);
            let style = context.style_of(if dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
            let visuals = &style.visuals;
            let input = visuals.text_edit_bg_color();
            let widgets = &visuals.widgets;
            assert!(contrast(widgets.inactive.text_color(), input) >= 4.5);
            assert!(contrast(visuals.weak_text_color(), input) >= 4.5);
            for state in [&widgets.inactive, &widgets.hovered, &widgets.active] {
                assert!(contrast(state.fg_stroke.color, state.bg_fill) >= 4.5);
                assert!(contrast(state.bg_stroke.color, state.bg_fill) >= 3.0);
                assert!(contrast(state.bg_stroke.color, input) >= 3.0);
            }
            assert!(contrast(visuals.selection.stroke.color, input) >= 4.5);
            assert!(visuals.selection.stroke.width >= 2.0);
        }
    }
}
