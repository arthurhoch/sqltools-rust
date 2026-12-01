use std::{fs, path::PathBuf, sync::Arc};

use eframe::egui::{
    self, Color32, ColorImage, Context, FontData, FontDefinitions, FontFamily, FontId, IconData,
    Pos2, Rect, TextureHandle, TextureOptions, Ui, vec2,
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

pub(super) struct Icons {
    file: Option<Strip>,
    connection: Option<Strip>,
    sql: Option<Strip>,
    results: Option<Strip>,
}

struct Strip {
    texture: TextureHandle,
    count: usize,
    size: f32,
}

impl Icons {
    pub(super) fn new(context: &Context) -> Self {
        Self {
            file: strip(
                context,
                "legacy-file-toolbar",
                include_bytes!("../../assets/FileToolbar.bmp"),
                19,
            ),
            connection: strip(
                context,
                "legacy-connection-toolbar",
                include_bytes!("../../assets/ConnectToolbar.bmp"),
                19,
            ),
            sql: strip(
                context,
                "legacy-sql-toolbar",
                include_bytes!("../../assets/SqlToolbar.bmp"),
                19,
            ),
            results: strip(
                context,
                "legacy-results-toolbar",
                include_bytes!("../../assets/BookletToolbar.bmp"),
                16,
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
        let button = if let Some(icon) = self.image(toolbar, index) {
            egui::Button::image(icon)
                .frame(false)
                .min_size(vec2(23.0, 22.0))
        } else {
            egui::Button::new(hint).frame(false)
        };
        ui.add_enabled(enabled, button)
            .on_hover_text(hint)
            .on_disabled_hover_text(hint)
            .clicked()
    }

    pub(super) fn image(&self, toolbar: Toolbar, index: usize) -> Option<egui::Image<'static>> {
        let strip = match toolbar {
            Toolbar::File => &self.file,
            Toolbar::Connection => &self.connection,
            Toolbar::Sql => &self.sql,
            Toolbar::Results => &self.results,
        }
        .as_ref()?;
        if index >= strip.count {
            return None;
        }
        let n = strip.count as f32;
        let uv = Rect::from_min_max(
            Pos2::new(index as f32 / n, 0.0),
            Pos2::new((index + 1) as f32 / n, 1.0),
        );
        Some(egui::Image::new((strip.texture.id(), vec2(strip.size, strip.size))).uv(uv))
    }
}

fn strip(context: &Context, name: &str, bytes: &[u8], size: usize) -> Option<Strip> {
    let mut image = bitmap(bytes, ImageFormat::Bmp)?;
    let width = image.width() as usize;
    let height = image.height() as usize;
    if height != size || !width.is_multiple_of(size) {
        return None;
    }
    for pixel in image.pixels_mut() {
        if pixel.0[..3] == [192, 192, 192] {
            pixel.0[3] = 0;
        }
    }
    let image = ColorImage::from_rgba_unmultiplied([width, height], image.as_raw());
    let texture = context.load_texture(name, image, TextureOptions::NEAREST);
    Some(Strip {
        texture,
        count: width / size,
        size: size as f32,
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
        visuals.selection.stroke.color = C::BLACK;
        visuals.widgets.inactive.bg_fill = C::from_gray(233);
        visuals.widgets.inactive.bg_stroke.color = C::from_gray(170);
        visuals.widgets.hovered.bg_fill = C::from_rgb(225, 238, 253);
        visuals.widgets.active.bg_fill = C::from_rgb(177, 209, 243);
        visuals.window_stroke.color = C::from_gray(160);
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
