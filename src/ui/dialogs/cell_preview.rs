use std::{borrow::Cow, fmt::Write as _, sync::Arc};

use eframe::egui::{self, Context, Id, Label, RichText, Ui};

const MAX_BYTES: usize = 256 * 1024;
const MAX_NODES: u32 = 4_096;
const MAX_DEPTH: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Markup {
    Html,
    Xml,
}

#[derive(Clone)]
struct Viewer {
    source: Arc<str>,
    preview: Option<Arc<Preview>>,
    showing_preview: bool,
}

enum Preview {
    Html(Vec<Span>),
    Xml(XmlNode),
    Unavailable(&'static str),
}

pub(super) fn show(context: &Context, title: &str, value: &str) -> bool {
    let id = Id::unique(("cell-value", title));
    let cache_id = Id::unique("cell-value-preview");
    let kind = markup(value);
    let mut viewer = kind.filter(|_| value.len() <= MAX_BYTES).map(|_| {
        context
            .data(|data| data.get_temp::<Viewer>(cache_id))
            .filter(|state| state.source.as_ref() == value)
            .unwrap_or_else(|| Viewer {
                source: Arc::from(value),
                preview: None,
                showing_preview: false,
            })
    });

    let mut open = true;
    egui::Window::new(title)
        .id(id)
        .open(&mut open)
        .default_width(560.0)
        .show(context, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Copy").clicked() {
                    context.copy_text(value.to_owned());
                }
                if let Some(state) = &mut viewer {
                    ui.separator();
                    ui.selectable_value(&mut state.showing_preview, false, "Raw");
                    ui.selectable_value(&mut state.showing_preview, true, "Preview");
                }
            });
            if let Some(state) = viewer.as_mut()
                && state.showing_preview
                && let Some(kind) = kind
            {
                let preview = state
                    .preview
                    .get_or_insert_with(|| Arc::new(parse(kind, value)));
                match preview.as_ref() {
                    Preview::Html(spans) => {
                        egui::ScrollArea::vertical()
                            .max_height(350.0)
                            .show(ui, |ui| {
                                show_html(ui, spans);
                            });
                        return;
                    }
                    Preview::Xml(root) => {
                        egui::ScrollArea::both().max_height(350.0).show(ui, |ui| {
                            show_xml(ui, root, 0);
                        });
                        return;
                    }
                    Preview::Unavailable(message) => {
                        ui.label(*message);
                    }
                }
            } else if kind.is_some() && value.len() > MAX_BYTES {
                ui.label("Preview available for values up to 256 KiB.");
            }
            egui::ScrollArea::both().max_height(350.0).show(ui, |ui| {
                ui.add(Label::new(RichText::new(value).monospace()).selectable(true));
            });
        });

    context.data_mut(|data| {
        if let Some(state) = viewer.filter(|_| open) {
            data.insert_temp(cache_id, state);
        } else {
            data.remove::<Viewer>(cache_id);
        }
    });
    open
}

fn markup(value: &str) -> Option<Markup> {
    let mut content = value[..value.floor_char_boundary(value.len().min(MAX_BYTES))]
        .trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    while let Some(comment) = content.strip_prefix("<!--") {
        content = comment.split_once("-->")?.1.trim_start();
    }
    let opening = content.strip_prefix('<')?;
    if let Some(doctype) = opening.get(..8)
        && doctype.eq_ignore_ascii_case("!DOCTYPE")
        && tag_name(opening[8..].trim_start()).eq_ignore_ascii_case("html")
    {
        return Some(Markup::Html);
    }
    let name = tag_name(opening);
    if name.is_empty() {
        return opening.starts_with(['!', '?']).then_some(Markup::Xml);
    }
    let name = name.to_ascii_lowercase();
    Some(if html_tag(&name) {
        Markup::Html
    } else {
        Markup::Xml
    })
}

fn parse(kind: Markup, value: &str) -> Preview {
    if value.len() > MAX_BYTES {
        return Preview::Unavailable("Preview available for values up to 256 KiB.");
    }
    match kind {
        Markup::Html => parse_html(value)
            .filter(|spans| spans.iter().any(|span| !span.text.trim().is_empty()))
            .map_or(
                Preview::Unavailable("No supported HTML content to preview."),
                Preview::Html,
            ),
        Markup::Xml => parse_xml(value).map_or(
            Preview::Unavailable(
                "XML preview requires a well-formed document within the size limits.",
            ),
            Preview::Xml,
        ),
    }
}

struct XmlNode {
    id: u32,
    label: String,
    children: Vec<XmlNode>,
}

fn parse_xml(value: &str) -> Option<XmlNode> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
        ..Default::default()
    };
    let document = roxmltree::Document::parse_with_options(
        value.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}'),
        options,
    )
    .ok()?;
    xml_node(document.root_element(), 0)
}

fn xml_node(node: roxmltree::Node<'_, '_>, depth: usize) -> Option<XmlNode> {
    if depth >= MAX_DEPTH {
        return None;
    }
    let mut label = String::from("<");
    let name = node.tag_name();
    if let Some(prefix) = name.namespace().and_then(|uri| node.lookup_prefix(uri)) {
        let _ = write!(label, "{prefix}:");
    }
    label.push_str(name.name());
    for attr in node.attributes() {
        label.push(' ');
        if let Some(prefix) = attr.namespace().and_then(|uri| node.lookup_prefix(uri)) {
            let _ = write!(label, "{prefix}:");
        }
        let _ = write!(label, "{}={:?}", attr.name(), attr.value());
    }
    if !node.has_children() {
        label.push_str(" />");
    } else {
        label.push('>');
    }

    let mut children = Vec::new();
    for child in node.children() {
        if child.is_element() {
            children.push(xml_node(child, depth + 1)?);
        } else if let Some(text) = child.text().filter(|text| !text.trim().is_empty()) {
            children.push(XmlNode {
                id: child.id().get(),
                label: if child.is_comment() {
                    format!("<!--{text}-->")
                } else {
                    text.to_owned()
                },
                children: Vec::new(),
            });
        }
    }
    Some(XmlNode {
        id: node.id().get(),
        label,
        children,
    })
}

fn show_xml(ui: &mut Ui, node: &XmlNode, depth: usize) {
    let text = RichText::new(&node.label).monospace();
    if node.children.is_empty() {
        ui.add(Label::new(text).selectable(true));
    } else {
        egui::CollapsingHeader::new(text)
            .id_salt(node.id)
            .default_open(depth < 2)
            .show(ui, |ui| {
                for child in &node.children {
                    show_xml(ui, child, depth + 1);
                }
            });
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Style {
    heading: u8,
    emphasis: bool,
    strong: bool,
    underline: bool,
    fixed: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct Span {
    style: Style,
    text: String,
}

#[derive(Default)]
struct Html {
    spans: Vec<Span>,
    styles: Vec<(String, Style)>,
    style: Style,
    pending_space: bool,
    in_row: bool,
    first_cell: bool,
}

impl Html {
    fn append(&mut self, text: &str) {
        if let Some(last) = self
            .spans
            .last_mut()
            .filter(|span| span.style == self.style)
        {
            last.text.push_str(text);
        } else {
            self.spans.push(Span {
                style: self.style,
                text: text.into(),
            });
        }
    }

    fn line(&mut self, explicit: bool) {
        self.pending_space = false;
        if explicit
            || self
                .spans
                .last()
                .is_some_and(|span| !span.text.ends_with('\n'))
        {
            self.append("\n");
        }
    }

    fn text(&mut self, text: &str) {
        let text = entities(text);
        if self.styles.iter().any(|(name, _)| name == "pre") {
            self.append(&text);
            return;
        }
        let mut visible = String::new();
        for ch in text.chars() {
            if ch.is_ascii_whitespace() {
                self.pending_space = !visible.is_empty()
                    || self
                        .spans
                        .last()
                        .is_some_and(|span| !span.text.ends_with('\n'));
            } else {
                if std::mem::take(&mut self.pending_space) {
                    visible.push(' ');
                }
                visible.push(ch);
            }
        }
        if !visible.is_empty() {
            self.append(&visible);
        }
    }

    fn tag(&mut self, name: &str, closed: bool) -> Option<()> {
        let heading = match name {
            "h1" => 1,
            "h2" => 2,
            "h3" => 3,
            "h4" | "h5" | "h6" => 4,
            _ => 0,
        };
        if heading != 0
            || matches!(
                name,
                "article"
                    | "section"
                    | "div"
                    | "p"
                    | "pre"
                    | "blockquote"
                    | "table"
                    | "tr"
                    | "ul"
                    | "ol"
                    | "li"
            )
        {
            self.line(false);
        }
        if closed {
            if let Some(index) = self.styles.iter().rposition(|(tag, _)| tag == name) {
                self.style = self.styles[index].1;
                self.styles.truncate(index);
            }
            if name == "tr" {
                self.in_row = false;
            }
            return Some(());
        }
        match name {
            "br" => self.line(true),
            "hr" => {
                self.line(false);
                self.append("────────");
                self.line(false);
            }
            "li" => self.append("• "),
            "tr" => {
                self.in_row = true;
                self.first_cell = true;
            }
            "td" | "th" if self.in_row && !std::mem::take(&mut self.first_cell) => {
                self.pending_space = false;
                self.append("   │   ");
            }
            _ => {}
        }
        let mut next = self.style;
        match name {
            "b" | "strong" | "th" => next.strong = true,
            "em" | "i" => next.emphasis = true,
            "a" | "u" => next.underline = true,
            "code" | "pre" | "kbd" | "samp" => next.fixed = true,
            _ if heading != 0 => {
                next.heading = heading;
                next.strong = true;
            }
            _ => return Some(()),
        }
        if self.styles.len() == MAX_DEPTH {
            return None;
        }
        self.styles.push((name.into(), self.style));
        self.style = next;
        Some(())
    }
}

fn parse_html(mut value: &str) -> Option<Vec<Span>> {
    let mut html = Html::default();
    let mut nodes = 0;
    while !value.is_empty() {
        nodes += 1;
        if nodes > MAX_NODES {
            return None;
        }
        if let Some(comment) = value.strip_prefix("<!--") {
            value = comment.split_once("-->")?.1;
        } else if let Some(opening) = value.strip_prefix('<') {
            if opening.starts_with(['!', '?']) {
                value = &opening[tag_end(opening)? + 1..];
                continue;
            }
            let (closed, content) = opening
                .strip_prefix('/')
                .map_or((false, opening), |text| (true, text));
            let name = tag_name(content);
            if name.is_empty() {
                html.text("<");
                value = opening;
                continue;
            }
            let end = tag_end(content)?;
            let self_closed = content[..end].trim_end().ends_with('/');
            value = &content[end + 1..];
            let name = name.to_ascii_lowercase();
            if !closed && hidden_html(&name) {
                value = after_closing_tag(value, &name).unwrap_or("");
            } else if html_tag(&name) {
                html.tag(&name, closed)?;
                if self_closed {
                    html.tag(&name, true)?;
                }
            }
        } else {
            let end = value.find('<').unwrap_or(value.len());
            html.text(&value[..end]);
            value = &value[end..];
        }
    }
    Some(html.spans)
}

fn tag_name(value: &str) -> &str {
    if !value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
    {
        return "";
    }
    let end = value
        .find(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | ':'))
        .unwrap_or(value.len());
    &value[..end]
}

fn tag_end(value: &str) -> Option<usize> {
    let mut quote = None;
    for (index, byte) in value.bytes().enumerate() {
        match (quote, byte) {
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(opening), closing) if opening == closing => quote = None,
            (None, b'>') => return Some(index),
            _ => {}
        }
    }
    None
}

fn after_closing_tag<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    value.match_indices("</").find_map(|(offset, _)| {
        let tail = &value[offset + 2..];
        let closing = tag_name(tail);
        if !closing.eq_ignore_ascii_case(name) {
            return None;
        }
        let close = tail[closing.len()..].trim_start().strip_prefix('>')?;
        Some(close)
    })
}

fn hidden_html(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "head"
            | "iframe"
            | "object"
            | "template"
            | "noscript"
            | "svg"
            | "math"
            | "textarea"
            | "audio"
            | "video"
            | "canvas"
    )
}

fn html_tag(name: &str) -> bool {
    hidden_html(name)
        || matches!(
            name,
            "html"
                | "body"
                | "main"
                | "div"
                | "article"
                | "section"
                | "span"
                | "p"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "blockquote"
                | "br"
                | "hr"
                | "a"
                | "b"
                | "strong"
                | "i"
                | "em"
                | "u"
                | "pre"
                | "code"
                | "kbd"
                | "samp"
                | "ul"
                | "ol"
                | "li"
                | "table"
                | "thead"
                | "tbody"
                | "tr"
                | "th"
                | "td"
                | "img"
                | "form"
                | "input"
        )
}

fn entities(mut value: &str) -> Cow<'_, str> {
    if !value.contains('&') {
        return Cow::Borrowed(value);
    }
    let mut text = String::with_capacity(value.len());
    while let Some((prefix, tail)) = value.split_once('&') {
        text.push_str(prefix);
        let length = tail.len().min(24);
        if let Some(end) = tail.as_bytes()[..length]
            .iter()
            .position(|byte| *byte == b';')
            && let Some(ch) = entity(&tail[..end])
        {
            text.push(ch);
            value = &tail[end + 1..];
        } else {
            text.push('&');
            value = tail;
        }
    }
    text.push_str(value);
    Cow::Owned(text)
}

fn entity(name: &str) -> Option<char> {
    let number = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        u32::from_str_radix(hex, 16).ok()?
    } else if let Some(decimal) = name.strip_prefix('#') {
        decimal.parse().ok()?
    } else {
        return Some(match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            "mdash" => '—',
            "ndash" => '–',
            "hellip" => '…',
            "copy" => '©',
            "reg" => '®',
            "euro" => '€',
            _ => return None,
        });
    };
    Some(
        char::from_u32(number)
            .filter(|ch| !ch.is_control())
            .unwrap_or('\u{fffd}'),
    )
}

fn show_html(ui: &mut Ui, spans: &[Span]) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    for span in spans {
        let size = match span.style.heading {
            1 => body * 1.65,
            2 => body * 1.4,
            3 => body * 1.2,
            4 => body * 1.1,
            _ => body,
        };
        let color = if span.style.strong {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        let font = if span.style.fixed {
            egui::FontId::monospace(size)
        } else {
            egui::FontId::proportional(size)
        };
        job.append(
            &span.text,
            0.0,
            egui::TextFormat {
                font_id: font,
                color,
                italics: span.style.emphasis,
                underline: if span.style.underline {
                    egui::Stroke::new(1.0, color)
                } else {
                    egui::Stroke::NONE
                },
                ..Default::default()
            },
        );
    }
    ui.add(Label::new(job).wrap().selectable(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible(spans: &[Span]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    #[test]
    fn previews_html_heading_table_entities_and_preformatted_text() {
        let value = "<!--metadata--><!DOCTYPE HTML><H2 title='1 > 0'>Name &amp; value</H2>
            <table><tr><th>Field</th><td>Ol&#225;</td></tr></table>
            <pre>one  two\n    three</pre><br>done&nbsp;here";
        assert_eq!(markup(value), Some(Markup::Html));
        let Preview::Html(spans) = parse(Markup::Html, value) else {
            panic!("Supported HTML did not render");
        };
        let text = visible(&spans);
        assert!(text.contains("Name & value\n"));
        assert!(text.contains("Field   │   Olá"));
        assert!(text.contains("one  two\n    three"));
        assert!(text.contains("done\u{a0}here"));
        assert!(
            spans
                .iter()
                .any(|span| span.style.heading == 2 && span.style.strong)
        );
        assert!(spans.iter().any(|span| span.style.fixed));
    }

    #[test]
    fn displays_only_inert_html_content() -> Result<(), &'static str> {
        let value = "<div onclick='action()'>Visible <script>doNotRender()</script>
            <style>@import 'https://example.invalid/theme.css'</style>
            <iframe src='https://example.invalid/frame'>Frame</iframe>
            <img src='file:///hidden'><a href='javascript:run()'>link</a>
            &lt;b&gt;literal&lt;/b&gt;</div>";
        let spans = parse_html(value).ok_or("Supported HTML did not render")?;
        let text = visible(&spans);
        assert!(text.contains("Visible"));
        assert!(text.contains("link"));
        assert!(text.contains("<b>literal</b>"));
        assert!(!text.contains("example.invalid"));
        assert!(!text.contains("doNotRender"));
        assert!(!text.contains("Frame"));
        assert!(!text.contains("hidden"));
        assert!(
            spans
                .iter()
                .any(|span| span.style.underline && span.text.contains("link"))
        );
        Ok(())
    }

    #[test]
    fn native_preview_does_not_load_resources_or_open_links() -> Result<(), &'static str> {
        struct RejectResources;

        impl egui::load::BytesLoader for RejectResources {
            fn id(&self) -> &str {
                "reject-preview-resources"
            }

            fn load(&self, _: &Context, _: &str) -> egui::load::BytesLoadResult {
                panic!("Preview asked egui to load an external resource");
            }

            fn forget(&self, _: &str) {}
            fn forget_all(&self) {}

            fn byte_size(&self) -> usize {
                0
            }
        }

        let spans = parse_html(
            "<a href='https://example.invalid'>link</a><img src='https://example.invalid/img'>",
        )
        .ok_or("Link and image fixture did not parse")?;
        let context = Context::default();
        context.add_bytes_loader(Arc::new(RejectResources));
        let mut target = egui::Pos2::ZERO;
        let mut initial = context.run_ui(egui::RawInput::default(), |ui| {
            target = show_html(ui, &spans).rect.center();
        });
        initial.textures_delta.clear();
        let mut output = context.run_ui(
            egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(target),
                    egui::Event::PointerButton {
                        pos: target,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: target,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                show_html(ui, &spans);
            },
        );
        assert!(
            !output
                .platform_output
                .commands
                .iter()
                .any(|command| matches!(command, egui::OutputCommand::OpenUrl(_)))
        );
        output.textures_delta.clear();
        Ok(())
    }

    #[test]
    fn preserves_xml_structure_and_keeps_entity_declarations_in_raw_view()
    -> Result<(), &'static str> {
        let value = "\u{feff} <?xml version='1.0'?><r:root xmlns:r='urn:report' ref='42'>
            <r:entry>Ol&#225; &amp; dados</r:entry><!--note--></r:root>";
        assert_eq!(markup(value), Some(Markup::Xml));
        let tree = parse_xml(value).ok_or("Well-formed XML did not render")?;
        assert_eq!(tree.label, "<r:root ref=\"42\">");
        assert_eq!(tree.children[0].label, "<r:entry>");
        assert_eq!(tree.children[0].children[0].label, "Olá & dados");
        assert_eq!(tree.children[1].label, "<!--note-->");

        let dtd = "<!DOCTYPE root [<!ENTITY external SYSTEM 'file:///example.invalid'>]>
            <root>&external;</root>";
        assert!(matches!(parse(Markup::Xml, dtd), Preview::Unavailable(_)));
        assert!(matches!(
            parse(Markup::Xml, "<root>"),
            Preview::Unavailable(_)
        ));
        assert_eq!(markup("select < less_than"), None);
        Ok(())
    }

    #[test]
    fn bounds_markup_bytes_depth_and_number_of_nodes() {
        let large = format!("<p>{}</p>", "x".repeat(MAX_BYTES));
        assert!(matches!(
            parse(Markup::Html, &large),
            Preview::Unavailable(_)
        ));
        let deep = format!(
            "{}x{}",
            "<b>".repeat(MAX_DEPTH + 1),
            "</b>".repeat(MAX_DEPTH + 1)
        );
        assert!(parse_html(&deep).is_none());
        let many = "<br>".repeat(MAX_NODES as usize + 1);
        assert!(parse_html(&many).is_none());
        let xml = format!("<r>{}</r>", "<node/>".repeat(MAX_NODES as usize));
        assert!(parse_xml(&xml).is_none());
        let deep = format!(
            "{}x{}",
            "<r>".repeat(MAX_DEPTH + 1),
            "</r>".repeat(MAX_DEPTH + 1)
        );
        assert!(parse_xml(&deep).is_none());
    }
}
