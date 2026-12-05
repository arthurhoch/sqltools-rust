use std::{
    borrow::Cow,
    collections::HashMap,
    ops::RangeInclusive,
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use eframe::egui;
use hayro::{PixmapSettings, RenderCache, RenderSettings, hayro_syntax::Pdf};
use krilla::{
    color::rgb,
    geom::{Path, PathBuilder, Point, Rect as PdfRect},
    page::PageSettings,
    paint::{Fill, FillRule, Stroke},
    surface::Surface,
    text::{Font, GlyphId, KrillaGlyph},
};
use parley::{
    FontContext, Layout, LayoutContext,
    fontique::Blob,
    style::{FontFamily, FontFamilyName, FontWeight, GenericFamily, StyleProperty},
};

use super::{
    Align, Document, Draw, Face, Page, PrintError, PrintMetadata, PrintSettings, PrintSource, Rect,
    layout,
};

type Result<T> = std::result::Result<T, PrintError>;

pub(crate) struct PreparedPrint {
    document: Document,
    settings: PrintSettings,
    fonts: PrintFonts,
    bytes: Arc<Vec<u8>>,
    preview: Pdf,
}

pub(crate) struct PreviewImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

pub(crate) fn prepare(
    source: PrintSource<'_>,
    settings: &PrintSettings,
    metadata: &PrintMetadata,
) -> Result<PreparedPrint> {
    let fonts = PrintFonts::discover();
    prepare_with_fonts(source, settings, metadata, fonts)
}

fn prepare_with_fonts(
    source: PrintSource<'_>,
    settings: &PrintSettings,
    metadata: &PrintMetadata,
    fonts: PrintFonts,
) -> Result<PreparedPrint> {
    let mut formatter = Typography::new(&fonts, settings.font_size);
    let document = layout::paginate(source, settings, metadata, |text, face| {
        Ok(formatter.line(text, face).full_width())
    })?;
    let pdf = encode(&document, &document.pages, &mut formatter)?;
    let bytes = Arc::new(pdf);
    let preview = Pdf::new(bytes.clone()).map_err(|_| PrintError::Preview)?;
    Ok(PreparedPrint {
        document,
        settings: settings.clone(),
        fonts,
        bytes,
        preview,
    })
}

impl PreparedPrint {
    pub(crate) fn pdf(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    pub(crate) fn page_count(&self) -> usize {
        self.document.pages.len()
    }

    pub(crate) fn preview(&self, page: usize, max_edge: u16) -> Result<PreviewImage> {
        let page = self
            .preview
            .pages()
            .get(page)
            .ok_or(PrintError::PageRange)?;
        let (width, height) = page.render_dimensions();
        let scale = f32::from(max_edge.clamp(1, 2400)) / width.max(height);
        let bitmap = hayro::render(
            page,
            &RenderCache::new(),
            &Default::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        Ok(PreviewImage {
            width: usize::from(bitmap.width()),
            height: usize::from(bitmap.height()),
            rgba: bitmap.data_as_u8_slice().to_vec(),
        })
    }

    pub(super) fn settings(&self) -> &PrintSettings {
        &self.settings
    }

    pub(super) fn pages_pdf(&self, range: RangeInclusive<usize>) -> Result<Cow<'_, [u8]>> {
        let first = range.start().checked_sub(1).ok_or(PrintError::PageRange)?;
        let last = *range.end();
        if first >= last || last > self.page_count() {
            return Err(PrintError::PageRange);
        }
        if first == 0 && last == self.page_count() {
            return Ok(Cow::Borrowed(self.pdf()));
        }
        let mut typography = Typography::new(&self.fonts, self.settings.font_size);
        encode(
            &self.document,
            &self.document.pages[first..last],
            &mut typography,
        )
        .map(Cow::Owned)
    }
}

#[derive(Default)]
struct PrintFonts {
    monospace: Vec<Blob<u8>>,
    proportional: Vec<Blob<u8>>,
    fallback: Vec<Blob<u8>>,
}

impl PrintFonts {
    fn discover() -> Self {
        let mut dirs = Vec::new();
        if let Some(dir) = std::env::var_os("SQLTOOLS_FONTS_DIR") {
            dirs.push(PathBuf::from(dir));
        }
        #[cfg(target_os = "windows")]
        if let Some(windows) = std::env::var_os("WINDIR") {
            dirs.push(PathBuf::from(windows).join("Fonts"));
        }
        #[cfg(target_os = "macos")]
        dirs.extend([
            "/System/Library/Fonts/Supplemental".into(),
            "/System/Library/Fonts".into(),
        ]);
        #[cfg(target_os = "linux")]
        dirs.extend([
            "/usr/share/fonts/truetype/msttcorefonts".into(),
            "/usr/share/fonts/truetype/liberation2".into(),
            "/usr/share/fonts/truetype/liberation".into(),
            "/usr/share/fonts/truetype/noto".into(),
            "/usr/share/fonts/opentype/noto".into(),
        ]);
        Self {
            monospace: load_faces(
                &dirs,
                &[
                    "Courier New.ttf",
                    "cour.ttf",
                    "courier.ttf",
                    "LiberationMono-Regular.ttf",
                ],
            ),
            proportional: load_faces(
                &dirs,
                &["Verdana.ttf", "verdana.ttf", "LiberationSans-Regular.ttf"],
            ),
            fallback: load_faces(
                &dirs,
                &[
                    "NotoSans-Regular.ttf",
                    "NotoSansCJK-Regular.ttc",
                    "NotoSansArabic-Regular.ttf",
                    "NotoSansDevanagari-Regular.ttf",
                    "Arial Unicode.ttf",
                    "msgothic.ttc",
                    "msyh.ttc",
                ],
            ),
        }
    }
}

use read_fonts::{CollectionRef, FontRef, TableProvider};

fn load_faces(directories: &[PathBuf], names: &[&str]) -> Vec<Blob<u8>> {
    names
        .iter()
        .filter_map(|name| {
            directories.iter().find_map(|dir| {
                let bytes = std::fs::read(dir.join(name)).ok()?;
                let face_count = CollectionRef::new(&bytes).map(|c| c.len()).unwrap_or(1);
                (0..face_count)
                    .all(|index| permitted(&bytes, index))
                    .then(|| Blob::new(Arc::new(bytes)))
            })
        })
        .collect()
}

fn permitted(bytes: &[u8], index: u32) -> bool {
    // Try to get font from collection or as single font
    let font = CollectionRef::new(bytes)
        .and_then(|c| c.get(index))
        .or_else(|_| FontRef::new(bytes));

    font.is_ok_and(|font| {
        font.os2().is_ok_and(|os2| {
            let fs_type = os2.fs_type();
            // fsType bits (OpenType spec):
            // 0 = Installable embedding
            // 1 = Restricted license embedding
            // 2 = Preview & Print embedding
            // 3 = Editable embedding
            // 4 = No subsetting
            let installable = (fs_type & 0x0001) != 0;
            let preview_print = (fs_type & 0x0004) != 0;
            let editable = (fs_type & 0x0008) != 0;
            let no_subsetting = (fs_type & 0x0010) != 0;

            (installable || preview_print || editable) && !no_subsetting
        })
    })
}

struct Typography {
    layout: LayoutContext<()>,
    fonts: FontContext,
    embedded: HashMap<(u64, u32), Font>,
    size: f32,
}

// Use the same font data as the UI. Referencing the TTF constants again from
// this crate can embed a second copy of each file in the Windows executable.
static BUNDLED_TEXT_FACES: LazyLock<(Blob<u8>, Blob<u8>)> = LazyLock::new(|| {
    let defaults = egui::FontDefinitions::default();
    let primary = |family| {
        let name = &defaults.families[&family][0];
        Blob::new(Arc::clone(&defaults.font_data[name].font))
    };
    (
        primary(egui::FontFamily::Monospace),
        primary(egui::FontFamily::Proportional),
    )
});

impl Typography {
    fn new(sources: &PrintFonts, size: f32) -> Self {
        let mut fonts = FontContext::new();
        let collection = &mut fonts.collection;
        let mut register = |sources: &[Blob<u8>], builtin: Blob<u8>| {
            sources
                .iter()
                .cloned()
                .chain([builtin])
                .flat_map(|font| {
                    collection
                        .register_fonts(font, None)
                        .into_iter()
                        .map(|(id, _)| id)
                })
                .collect::<Vec<_>>()
        };
        let (mono, sans) = &*BUNDLED_TEXT_FACES;
        let monospace = register(&sources.monospace, mono.clone());
        let proportional = register(&sources.proportional, sans.clone());
        let fallback = register(
            &sources.fallback,
            Blob::new(Arc::new(epaint_default_fonts::NOTO_EMOJI_REGULAR)),
        );
        collection.set_generic_families(
            GenericFamily::Monospace,
            monospace.into_iter().chain(fallback.iter().copied()),
        );
        collection.set_generic_families(
            GenericFamily::SansSerif,
            proportional.into_iter().chain(fallback.iter().copied()),
        );
        collection.set_generic_families(GenericFamily::Emoji, fallback.into_iter().rev());
        Self {
            layout: LayoutContext::new(),
            fonts,
            embedded: HashMap::new(),
            size,
        }
    }

    fn line(&mut self, text: &str, face: Face) -> Layout<()> {
        let family = if face == Face::Worksheet {
            GenericFamily::Monospace
        } else {
            GenericFamily::SansSerif
        };
        let mut builder = self
            .layout
            .ranged_builder(&mut self.fonts, text, 1.0, false);
        builder.push_default(StyleProperty::FontFamily(FontFamily::Single(
            FontFamilyName::Generic(family),
        )));
        builder.push_default(StyleProperty::FontSize(self.size));
        if face == Face::Heading {
            builder.push_default(StyleProperty::FontWeight(FontWeight::new(700.0)));
        }
        let mut line = builder.build(text);
        line.break_all_lines(None);
        line
    }

    fn draw(
        &mut self,
        surface: &mut Surface<'_>,
        rect: Rect,
        face: Face,
        align: Align,
        value: &str,
        monochrome: bool,
    ) -> Result<()> {
        if value.trim().is_empty() {
            return Ok(());
        }
        let layout = self.line(value, face);
        let Some(line) = layout.lines().next() else {
            return Ok(());
        };
        let metrics = line.metrics();
        let spare = (rect.width - metrics.advance).max(0.0);
        let mut x = rect.x
            + match align {
                Align::Start => 0.0,
                Align::Center => spare / 2.0,
                Align::End => spare,
            };
        let content_height = metrics.content_block_max_coord - metrics.content_block_min_coord;
        let baseline_in_content = metrics.baseline - metrics.content_block_min_coord;
        let y = rect.y + (rect.height - content_height).max(0.0) / 2.0 + baseline_in_content;
        let color = if !monochrome && face == Face::Heading {
            rgb::Color::new(21, 52, 75)
        } else {
            rgb::Color::new(0, 0, 0)
        };
        surface.set_stroke(None);
        surface.set_fill(Some(Fill {
            paint: color.into(),
            ..Default::default()
        }));
        surface.push_clip_path(&rectangle(rect)?, &FillRule::NonZero);
        let result = self.draw_glyphs(surface, line.runs(), &mut x, y, value);
        surface.pop();
        result
    }

    fn draw_glyphs<'a>(
        &mut self,
        surface: &mut Surface<'_>,
        runs: impl Iterator<Item = parley::Run<'a, ()>>,
        x: &mut f32,
        y: f32,
        text: &str,
    ) -> Result<()> {
        for run in runs {
            let font = run.font().clone();
            let (bytes, id) = font.data.into_raw_parts();
            let key = (id, font.index);
            if let std::collections::hash_map::Entry::Vacant(entry) = self.embedded.entry(key) {
                let font = Font::new(bytes.into(), font.index).ok_or(PrintError::Font)?;
                entry.insert(font);
            }
            let font = self.embedded.get(&key).ok_or(PrintError::Font)?.clone();
            let size = run.font_size();
            let mut glyphs = Vec::<KrillaGlyph>::new();
            let mut advance = 0.0;
            for cluster in run.visual_clusters() {
                if cluster.is_ligature_continuation() {
                    if let Some(last) = glyphs.last_mut() {
                        last.text_range.start =
                            last.text_range.start.min(cluster.text_range().start);
                        last.text_range.end = last.text_range.end.max(cluster.text_range().end);
                    }
                    continue;
                }
                for glyph in cluster.glyphs() {
                    let range = cluster.text_range();
                    if glyph.id == 0 && !text[range.clone()].chars().all(char::is_whitespace) {
                        return Err(PrintError::MissingGlyph);
                    }
                    glyphs.push(KrillaGlyph::new(
                        GlyphId::new(glyph.id),
                        glyph.advance / size,
                        glyph.x / size,
                        glyph.y / size,
                        0.0,
                        range,
                        None,
                    ));
                    advance += glyph.advance;
                }
            }
            if !glyphs.is_empty() {
                surface.draw_glyphs(Point::from_xy(*x, y), &glyphs, font, text, size, false);
                *x += advance;
            }
        }
        Ok(())
    }
}

fn rectangle(rect: Rect) -> Result<Path> {
    let mut path = PathBuilder::new();
    path.push_rect(
        PdfRect::from_xywh(rect.x, rect.y, rect.width, rect.height).ok_or(PrintError::PageSize)?,
    );
    path.finish().ok_or(PrintError::PageSize)
}

fn encode(document: &Document, pages: &[Page], typography: &mut Typography) -> Result<Vec<u8>> {
    let mut pdf = krilla::Document::new();
    let settings =
        PageSettings::from_wh(document.width, document.height).ok_or(PrintError::PageSize)?;
    for page in pages {
        let mut output = pdf.start_page_with(settings.clone());
        let mut surface = output.surface();
        for draw in &page.draw {
            match draw {
                Draw::Text {
                    rect,
                    face,
                    align,
                    value,
                } => typography.draw(
                    &mut surface,
                    *rect,
                    *face,
                    *align,
                    value,
                    document.monochrome,
                )?,
                Draw::Box { rect, header } => {
                    let color = if *header && !document.monochrome {
                        rgb::Color::new(229, 238, 247)
                    } else if *header {
                        rgb::Color::new(236, 236, 236)
                    } else {
                        rgb::Color::new(255, 255, 255)
                    };
                    surface.set_fill(Some(Fill {
                        paint: color.into(),
                        ..Default::default()
                    }));
                    surface.set_stroke(Some(Stroke {
                        width: 0.45,
                        paint: rgb::Color::new(160, 160, 160).into(),
                        ..Default::default()
                    }));
                    surface.draw_path(&rectangle(*rect)?);
                }
            }
        }
        surface.finish();
        output.finish();
    }
    pdf.finish().map_err(|_| PrintError::Pdf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printing::{POINTS_PER_MM, PaperSize};

    fn metadata() -> PrintMetadata {
        PrintMetadata {
            title: "São Paulo.sql".into(),
            short_date: "2026-12-01".into(),
            long_date: "Tuesday, December 1, 2026".into(),
            local_time: "16:32:00".into(),
            time_24h: "16:32:00".into(),
        }
    }

    #[test]
    fn print_fallbacks_use_the_original_typefaces() {
        let (mono, sans) = &*BUNDLED_TEXT_FACES;
        assert_eq!(mono.as_ref(), epaint_default_fonts::HACK_REGULAR);
        assert_eq!(sans.as_ref(), epaint_default_fonts::UBUNTU_LIGHT);
    }

    #[test]
    fn unicode_document_renders_the_generated_pdf_at_a_bounded_size() {
        fn assert_send<T: Send>() {}
        assert_send::<PreparedPrint>();
        let settings = PrintSettings {
            paper: PaperSize::Letter,
            landscape: true,
            ..Default::default()
        };
        let source = PrintSource::Worksheet {
            text: "SELECT 'São Paulo – Αθήνα – Київ 🌎' FROM dual;\n\tSELECT 'a\u{301}' FROM dual;",
            first_line: 1,
            tab_width: 4,
        };
        let ready =
            prepare_with_fonts(source, &settings, &metadata(), PrintFonts::default()).unwrap();
        assert_eq!(ready.page_count(), 1);
        assert!(ready.pdf().starts_with(b"%PDF-"));
        let page = ready.preview.pages().first().unwrap();
        let (width, height) = page.render_dimensions();
        assert!((width - 279.4 * POINTS_PER_MM).abs() < 0.1);
        assert!((height - 215.9 * POINTS_PER_MM).abs() < 0.1);
        let image = ready.preview(0, 512).unwrap();
        assert_eq!(image.width, 512);
        assert!(image.height < image.width);
        assert_eq!(image.rgba.len(), image.width * image.height * 4);
        assert!(
            image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[0] < 128)
        );
        assert!(matches!(ready.preview(1, 512), Err(PrintError::PageRange)));
    }

    #[test]
    fn selected_page_pdf_retains_the_original_bounds_and_validates_the_range() {
        let mut settings = PrintSettings::default();
        settings.margins.top_mm = 10.0;
        settings.margins.bottom_mm = 245.0;
        let text = "SELECT 'hello' FROM dual;\n".repeat(50);
        let source = PrintSource::Worksheet {
            text: &text,
            first_line: 1,
            tab_width: 4,
        };
        let ready =
            prepare_with_fonts(source, &settings, &metadata(), PrintFonts::default()).unwrap();
        assert!(ready.page_count() >= 3);
        assert!(matches!(
            ready.pages_pdf(1..=ready.page_count()),
            Ok(Cow::Borrowed(_))
        ));
        let second = ready.pages_pdf(2..=2).unwrap();
        let pdf = Pdf::new(second.into_owned()).unwrap();
        assert_eq!(pdf.pages().len(), 1);
        assert_eq!(
            pdf.pages().first().unwrap().render_dimensions(),
            ready.preview.pages().get(1).unwrap().render_dimensions()
        );
        assert!(matches!(ready.pages_pdf(0..=1), Err(PrintError::PageRange)));
        assert!(matches!(
            ready.pages_pdf(2..=ready.page_count() + 1),
            Err(PrintError::PageRange)
        ));

        let job = super::super::PrintJob {
            printer: "isolated fake queue".into(),
            copies: 2,
            pages: 2..=2,
        };
        let mut submissions = 0;
        super::super::spool::submit_with(&ready, &job, |bytes, settings, job| {
            submissions += 1;
            assert_eq!(job.copies, 2);
            assert_eq!(settings.paper, PaperSize::A4);
            let pdf = Pdf::new(bytes.to_vec()).unwrap();
            assert_eq!(pdf.pages().len(), 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(submissions, 1);
        let invalid = super::super::PrintJob {
            pages: 0..=1,
            ..job
        };
        assert!(matches!(
            super::super::spool::submit_with(&ready, &invalid, |_, _, _| panic!(
                "invalid pages must be rejected before submission"
            )),
            Err(PrintError::PageRange)
        ));
    }
}
