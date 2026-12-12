use std::{fs, path::PathBuf, sync::Arc};

use eframe::egui::{
    self, Color32, ColorImage, Context, FontData, FontDefinitions, FontFamily, FontId, IconData,
    Pos2, Rect, Stroke, TextureHandle, TextureOptions, Ui, vec2,
};
use image::ImageFormat;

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
    FontId::new(10.7, FontFamily::Name(GRID_FONT.into()))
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
    let grid = FontFamily::Name(GRID_FONT.into());
    fonts.families.insert(grid.clone(), proportional);
    if let Some(data) = load_font(
        &dirs,
        &["Verdana.ttf", "verdana.ttf", "LiberationSans-Regular.ttf"],
    ) {
        install(&mut fonts, "SQLTools Verdana", grid, data);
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
        let button = if let Some(icon) = self.image(toolbar, index, ui.visuals().dark_mode) {
            egui::Button::image(icon)
                .frame(false)
                .min_size(vec2(23.0, 22.0))
        } else {
            egui::Button::new(hint).frame(false)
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

    pub(super) fn image(
        &self,
        toolbar: Toolbar,
        index: usize,
        dark: bool,
    ) -> Option<egui::Image<'static>> {
        let strip = match toolbar {
            Toolbar::File => &self.file,
            Toolbar::Connection => &self.connection,
            Toolbar::Sql => &self.sql,
            Toolbar::Results => &self.results,
        }
        .as_ref()?;
        strip.image(index, dark)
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
        self.objects.as_ref()?.image(index, dark)
    }
}

impl Strip {
    fn image(&self, index: usize, dark: bool) -> Option<egui::Image<'static>> {
        if index >= self.count {
            return None;
        }
        let uv = Rect::from_min_max(
            Pos2::new(index as f32 * self.uv_step, 0.0),
            Pos2::new((index + 1) as f32 * self.uv_step, 1.0),
        );
        let texture = if dark {
            &self.dark_texture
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
    for pixel in image.pixels_mut().filter(|pixel| pixel[3] > 0) {
        let [red, green, blue, _] = pixel.0.map(u32::from);
        let brightness = (2126 * red + 7152 * green + 722 * blue) / 10000;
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
        visuals.panel_fill = C::from_gray(240);
        visuals.window_fill = C::from_gray(240);
        visuals.extreme_bg_color = C::WHITE;
        visuals.faint_bg_color = C::from_gray(245);
        visuals.override_text_color = Some(C::BLACK);
        visuals.selection.bg_fill = C::from_rgb(167, 209, 255);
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
            C::from_rgb(94, 105, 118),
            C::from_rgb(36, 80, 134),
            C::from_rgb(0, 57, 122),
            C::from_rgb(230, 240, 253),
            C::from_rgb(205, 226, 252),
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
            .insert(egui::TextStyle::Body, FontId::proportional(11.3));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(11.3));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(10.7));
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
