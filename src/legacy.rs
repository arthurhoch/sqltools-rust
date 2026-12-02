use std::{
    borrow::Cow,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use roxmltree::{Document, Node};

use crate::{
    oracle::{Profile, Role, Target},
    workspace::{
        DiskVersion, Encoding, LineEnding, Worksheet, Workspace, decode_sql, prepare_editor_text,
        read_sql,
    },
};

pub(crate) const WORKSPACE_SIGNATURE: &[u8] = b"{OpenEditor.Workspace.V1}";

pub(crate) fn workspace_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "sqltools-workspace" | "oe-workspace" | "oe-snapshot"
            )
        })
}

pub(crate) fn legacy_workspace(path: &Path) -> bool {
    extension_is(path, "oe-workspace") || extension_is(path, "oe-snapshot")
}

pub(crate) fn snapshot_extension(path: &Path) -> bool {
    extension_is(path, "oe-snapshot")
}

fn extension_is(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
}

pub(crate) fn read_workspace(path: &Path, data: &[u8]) -> io::Result<Workspace> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid SQLTools 2.0 workspace record.",
        )
    };
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    let mut active = 0;
    let mut worksheets = Vec::new();
    let mut records = Records { remaining: data };
    let mut next = records.read()?;
    loop {
        let (kind, payload) = next;
        if kind == RecordKind::End {
            if !payload.is_empty() || !records.remaining.is_empty() {
                return Err(invalid());
            }
            break;
        }
        if kind != RecordKind::Description || worksheets.len() >= 1_000 {
            return Err(invalid());
        }
        let (description, _) = decode_sql(payload.to_vec())?;
        // Classic SQLTools writes an XML declaration using version "1,0" and encoding "0".
        let start = description.find("<File").ok_or_else(invalid)?;
        let xml = Document::parse(&description[start..]).map_err(io::Error::other)?;
        let meta = xml.root_element();
        if !meta.has_tag_name("File") {
            return Err(invalid());
        }
        let saved_path = meta.attribute("path").unwrap_or_default();
        let path = legacy_path(base, saved_path);
        let is_active = meta.attribute("active") == Some("1");
        let modified = meta.attribute("modified") == Some("1");
        let title = meta
            .attribute("title")
            .filter(|title| !title.is_empty())
            .map(ToOwned::to_owned);
        let view = meta.children().find(|node| node.has_tag_name("View"));
        let caret_line = view
            .and_then(|node| number(node, "pos_line"))
            .and_then(|line| line.checked_add(1));
        let caret_column = view
            .and_then(|node| number(node, "pos_column"))
            .and_then(|column| column.checked_add(1));
        let mut bookmarks: Vec<_> = meta
            .children()
            .filter(|node| node.has_tag_name("Bookmarks"))
            .flat_map(|node| {
                node.children()
                    .filter(|child| child.has_tag_name("Bookmark"))
            })
            .filter_map(|bookmark| number(bookmark, "line").and_then(|line| line.checked_add(1)))
            .collect();
        bookmarks.sort_unstable();
        bookmarks.dedup();
        let mut numbered_bookmarks = [None; 10];
        for bookmark in meta
            .children()
            .filter(|node| node.has_tag_name("RandomBookmark"))
            .flat_map(|node| {
                node.children()
                    .filter(|child| child.has_tag_name("Bookmark"))
            })
        {
            if let (Some(id), Some(line)) = (number(bookmark, "id"), number(bookmark, "line"))
                && let Some(slot) = numbered_bookmarks.get_mut(id)
            {
                *slot = line.checked_add(1);
            }
        }

        next = records.read()?;
        let disk = path
            .as_deref()
            .filter(|path| path.is_file())
            .and_then(|path| Worksheet::open(path.to_path_buf()).ok());
        let disk_version = if modified {
            legacy_disk_version(meta).or_else(|| disk.as_ref()?.disk_version)
        } else {
            disk.as_ref().and_then(|sheet| sheet.disk_version)
        };
        let (text, encoding, file_path, modified, line_ending) = if next.0 == RecordKind::Data {
            let (text, encoding) = decode_legacy_text(meta, next.1)?;
            let (text, line_ending) = prepare_editor_text(text);
            next = records.read()?;
            if !saved_path.is_empty() && disk.is_none() {
                (text, encoding, None, true, line_ending)
            } else {
                (text, encoding, path, modified, line_ending)
            }
        } else if let Some(sheet) = disk {
            (sheet.text, sheet.encoding, path, false, sheet.line_ending)
        } else if !saved_path.is_empty() {
            let path = saved_path.replace(['\r', '\n'], " ");
            (
                format!("-- Locate the original worksheet: {path}\n"),
                Default::default(),
                None,
                false,
                LineEnding::default(),
            )
        } else {
            (
                String::new(),
                Default::default(),
                None,
                false,
                LineEnding::default(),
            )
        };
        if is_active {
            active = worksheets.len();
        }
        worksheets.push(Worksheet {
            text,
            path: file_path,
            label: title,
            caret_line,
            caret_column,
            encoding,
            line_ending: meta
                .attribute("line_ending")
                .and_then(LineEnding::from_storage)
                .unwrap_or(line_ending),
            modified,
            bookmarks,
            numbered_bookmarks,
            disk_version,
        });
    }
    Ok(Workspace::new(active, worksheets))
}

const WINDOWS_UNIX_EPOCH: u64 = 116_444_736_000_000_000;

fn legacy_disk_version(node: Node<'_, '_>) -> Option<DiskVersion> {
    let bytes = node.attribute("file_size")?.parse().ok()?;
    let ticks = node
        .attribute("file_time")?
        .parse::<u64>()
        .ok()?
        .checked_sub(WINDOWS_UNIX_EPOCH)?;
    let elapsed = Duration::new(ticks / 10_000_000, (ticks % 10_000_000) as u32 * 100);
    Some(DiskVersion {
        bytes,
        modified: UNIX_EPOCH.checked_add(elapsed)?,
    })
}

fn decode_legacy_text(node: Node<'_, '_>, bytes: &[u8]) -> io::Result<(String, Encoding)> {
    let Some(info) = node.children().find(|node| node.has_tag_name("Encoding")) else {
        return decode_sql(bytes.to_vec());
    };
    let codepage = number(info, "codepage");
    let (text, detected) = match codepage {
        Some(0 | 1252) => (
            encoding_rs::WINDOWS_1252
                .decode_without_bom_handling(bytes)
                .0
                .into_owned(),
            Encoding::Windows1252,
        ),
        _ => decode_sql(bytes.to_vec())?,
    };
    let file_encoding = match (
        number(info, "save_codepage").or_else(|| number(info, "open_codepage")),
        number(info, "save_bom").or_else(|| number(info, "open_bom")),
    ) {
        (Some(65001), Some(3)) => Encoding::Utf8Bom,
        (Some(65001), _) => Encoding::Utf8,
        (Some(1200), _) => Encoding::Utf16Le,
        (Some(1201), _) => Encoding::Utf16Be,
        (Some(0 | 1252), _) => Encoding::Windows1252,
        _ => detected,
    };
    Ok((text, file_encoding))
}

pub(crate) fn write_workspace(
    workspace: &Workspace,
    destination: Option<&Path>,
    output: &mut impl Write,
) -> io::Result<()> {
    use std::fmt::Write as _;
    let base = destination.map(|path| path.parent().unwrap_or_else(|| Path::new(".")));
    for (index, sheet) in workspace.worksheets.iter().enumerate() {
        let path = match (sheet.path.as_deref(), base) {
            (None, _) => Cow::Borrowed(Path::new("")),
            (Some(path), Some(base)) => Cow::Borrowed(path.strip_prefix(base).unwrap_or(path)),
            (Some(path), None) if path.is_absolute() => Cow::Borrowed(path),
            (Some(path), None) => Cow::Owned(std::path::absolute(path)?),
        };
        let mut description = format!(
            "<File title=\"{}\" path=\"{}\" modified=\"{}\" active=\"{}\" line_ending=\"{}\"",
            xml_attribute(sheet.title())?,
            xml_attribute(&path.to_string_lossy())?,
            u8::from(sheet.modified),
            u8::from(index == workspace.active),
            sheet.line_ending.storage_name(),
        );
        if sheet.modified
            && let Some(stamp) = sheet.disk_version
            && let Ok(elapsed) = stamp.modified.duration_since(UNIX_EPOCH)
            && let Ok(ticks) = u64::try_from(elapsed.as_nanos() / 100)
            && let Some(filetime) = ticks.checked_add(WINDOWS_UNIX_EPOCH)
        {
            write!(
                description,
                " file_time=\"{filetime}\" file_size=\"{}\"",
                stamp.bytes
            )
            .map_err(io::Error::other)?;
        }
        let (codepage, bom) = match sheet.encoding {
            Encoding::Utf8 => (65001, 0),
            Encoding::Utf8Bom => (65001, 3),
            Encoding::Utf16Le => (1200, 2),
            Encoding::Utf16Be => (1201, 2),
            Encoding::Windows1252 => (1252, 0),
        };
        write!(
            description,
            "><Encoding codepage=\"65001\" open_codepage=\"{codepage}\" open_bom=\"{bom}\" save_codepage=\"{codepage}\" save_bom=\"{bom}\"/>"
        ).map_err(io::Error::other)?;
        if !sheet.bookmarks.is_empty() {
            description.push_str("<Bookmarks>");
            for line in &sheet.bookmarks {
                write!(
                    description,
                    "<Bookmark line=\"{}\"/>",
                    line.saturating_sub(1)
                )
                .map_err(io::Error::other)?;
            }
            description.push_str("</Bookmarks>");
        }
        if sheet.numbered_bookmarks.iter().any(Option::is_some) {
            description.push_str("<RandomBookmark>");
            for (id, line) in sheet.numbered_bookmarks.iter().enumerate() {
                if let Some(line) = line {
                    write!(
                        description,
                        "<Bookmark id=\"{id}\" line=\"{}\"/>",
                        line.saturating_sub(1),
                    )
                    .map_err(io::Error::other)?;
                }
            }
            description.push_str("</RandomBookmark>");
        }
        if let Some(line) = sheet.caret_line {
            write!(
                description,
                "<View pos_line=\"{}\" pos_column=\"{}\"/>",
                line.saturating_sub(1),
                sheet.caret_column.unwrap_or(1).saturating_sub(1)
            )
            .map_err(io::Error::other)?;
        }
        description.push_str("</File>");
        write_record(output, "{DSC}", description.as_bytes())?;
        if sheet.modified || sheet.path.is_none() || (destination.is_none() && !path.is_file()) {
            write_record(output, "{DAT}", sheet.saved_text().as_bytes())?;
        }
    }
    write_record(output, "{EOF}", &[])
}

fn write_record(output: &mut impl Write, kind: &str, bytes: &[u8]) -> io::Result<()> {
    let length = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    output.write_all(WORKSPACE_SIGNATURE)?;
    write!(output, "{kind}{{{length:08X}}}")?;
    output.write_all(bytes)
}

fn xml_attribute(value: &str) -> io::Result<String> {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\t' => escaped.push_str("&#9;"),
            '\r' => escaped.push_str("&#13;"),
            '\n' => escaped.push_str("&#10;"),
            character if character < ' ' || matches!(character, '\u{FFFE}' | '\u{FFFF}') => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "A worksheet path or title contains a character unsupported by legacy workspaces.",
                ));
            }
            character => escaped.push(character),
        }
    }
    Ok(escaped)
}

fn legacy_path(base: &Path, value: &str) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    let path = if cfg!(windows) {
        PathBuf::from(value)
    } else {
        PathBuf::from(value.replace('\\', "/"))
    };
    if path.is_absolute() {
        return Some(path);
    }
    if value.as_bytes().get(1) == Some(&b':') {
        return None;
    }
    Some(base.join(path))
}

fn number(node: Node<'_, '_>, name: &str) -> Option<usize> {
    node.attribute(name)?.parse().ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordKind {
    Description,
    Data,
    End,
}

struct Records<'a> {
    remaining: &'a [u8],
}

impl<'a> Records<'a> {
    fn read(&mut self) -> io::Result<(RecordKind, &'a [u8])> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Truncated or invalid SQLTools workspace.",
            )
        };
        let rest = self
            .remaining
            .strip_prefix(WORKSPACE_SIGNATURE)
            .ok_or_else(invalid)?;
        let (header, rest) = rest.split_at_checked(15).ok_or_else(invalid)?;
        let kind = match &header[..5] {
            b"{DSC}" => RecordKind::Description,
            b"{DAT}" => RecordKind::Data,
            b"{EOF}" => RecordKind::End,
            _ => return Err(invalid()),
        };
        if header[5] != b'{' || header[14] != b'}' {
            return Err(invalid());
        }
        let field = std::str::from_utf8(&header[6..14]).map_err(|_| invalid())?;
        let length = usize::from_str_radix(field, 16).map_err(|_| invalid())?;
        let (payload, rest) = rest.split_at_checked(length).ok_or_else(invalid)?;
        self.remaining = rest;
        Ok((kind, payload))
    }
}

pub(crate) fn read_profiles(path: &Path) -> io::Result<Vec<Profile>> {
    let (text, _) = read_sql(path)?;
    let xml = Document::parse(&text).map_err(io::Error::other)?;
    let root = xml.root_element();
    if !root.has_tag_name("SQLTools") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Choose a SQLTools connections XML file.",
        ));
    }
    let settings = root.children().find(|node| node.has_tag_name("Settings"));
    let connections = settings
        .and_then(|settings| {
            settings
                .children()
                .find(|node| node.has_tag_name("Connections"))
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "The XML contains no SQLTools connection list.",
            )
        })?;
    Ok(connections
        .children()
        .filter(|node| node.has_tag_name("Connection"))
        .filter_map(|node| {
            let username = node.attribute("User").unwrap_or_default().trim();
            let name = node.attribute("Tag").unwrap_or_default().trim();
            let direct = matches!(node.attribute("Direct"), Some("1" | "true"));
            let (target, database, host) = if direct {
                let target = if matches!(node.attribute("UseService"), Some("1" | "true")) {
                    Target::Service
                } else {
                    Target::Sid
                };
                (
                    target,
                    node.attribute("Sid").unwrap_or_default(),
                    node.attribute("Host").unwrap_or_default(),
                )
            } else {
                (Target::Tns, node.attribute("Alias").unwrap_or_default(), "")
            };
            if username.is_empty() || database.is_empty() {
                return None;
            }
            Some(Profile {
                name: if name.is_empty() {
                    format!("{username}@{database}")
                } else {
                    name.into()
                },
                username: username.into(),
                database: database.into(),
                target,
                host: host.into(),
                port: node
                    .attribute("Port")
                    .and_then(|port| port.parse().ok())
                    .filter(|&port| port > 0)
                    .unwrap_or(1521),
                role: match node.attribute("Mode") {
                    Some("1") => Role::Sysdba,
                    Some("2") => Role::Sysoper,
                    _ => Role::Normal,
                },
                ..Default::default()
            })
        })
        .collect())
}

#[derive(Clone)]
pub(crate) struct Template {
    pub name: String,
    pub keyword: String,
    pub text: String,
    pub line: usize,
    pub column: usize,
    pub min_prefix: usize,
}

pub(crate) fn templates() -> &'static [Template] {
    static TEMPLATES: std::sync::OnceLock<Vec<Template>> = std::sync::OnceLock::new();
    TEMPLATES.get_or_init(|| {
        Document::parse(include_str!("../assets/legacy-plsql-templates.xml"))
            .ok()
            .into_iter()
            .flat_map(|xml| {
                xml.descendants()
                    .filter(|node| node.has_tag_name("Template"))
                    .filter_map(|node| {
                        Some(Template {
                            name: node.attribute("Name")?.into(),
                            keyword: node.attribute("Keyword")?.to_ascii_uppercase(),
                            text: node.text()?.replace("\r\n", "\n"),
                            line: number(node, "CurLine").unwrap_or(0),
                            column: number(node, "CurPos").unwrap_or(0),
                            min_prefix: number(node, "MinLength").unwrap_or(1),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: &str, payload: &str) -> String {
        format!(
            "{{OpenEditor.Workspace.V1}}{{{kind}}}{{{:08X}}}{payload}",
            payload.len()
        )
    }

    #[test]
    fn recovers_snapshot_text_bookmarks_and_relative_file() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        std::fs::write(directory.path().join("saved.sql"), "SELECT 1;")?;
        let workspace = [
            record("DSC", r#"<?xml version="1,0" encoding="0"?><File path=".\saved.sql" title="saved.sql" />"#),
            record("DSC", r#"<File title="Untitled 2" path="" modified="1" active="1"><Bookmarks><Bookmark line="2"/></Bookmarks><View pos_line="4"/></File>"#),
            record("DAT", "SELECT 'São Paulo';\r\n"),
            record("EOF", ""),
        ].concat();
        let loaded = read_workspace(
            &directory.path().join("workspace.oe-workspace"),
            workspace.as_bytes(),
        )?;
        assert_eq!(loaded.active, 1);
        assert_eq!(loaded.worksheets[0].text, "SELECT 1;");
        let unsaved = &loaded.worksheets[1];
        assert_eq!(unsaved.text, "SELECT 'São Paulo';\r\n");
        assert_eq!(unsaved.title(), "Untitled 2");
        assert_eq!(unsaved.bookmarks, [3]);
        assert_eq!(unsaved.caret_line, Some(5));
        assert!(unsaved.modified);
        assert!(
            read_workspace(
                Path::new("x.oe-workspace"),
                &workspace.as_bytes()[..workspace.len() - 1]
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn saves_classic_workspace_records_with_utf8_payload_and_file_encoding() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("demo.oe-workspace");
        let mut opened = Worksheet::new("select 1;".into());
        opened.save(directory.path().join("saved.sql"))?;
        let mut draft = Worksheet::new("select 'Ålesund';\r\n".into());
        draft.label = Some("Draft <&> \"A\"".into());
        draft.encoding = Encoding::Utf16Le;
        draft.caret_line = Some(1);
        draft.caret_column = Some(8);
        draft.bookmarks = vec![1];
        draft.numbered_bookmarks[9] = Some(1);
        Workspace::new(1, vec![opened, draft]).save(&path)?;

        let raw = std::fs::read(&path)?;
        assert!(raw.starts_with(WORKSPACE_SIGNATURE));
        let loaded = Workspace::load(&path)?;
        assert_eq!(loaded.active, 1);
        assert_eq!(loaded.worksheets[0].text, "select 1;");
        let draft = &loaded.worksheets[1];
        assert_eq!(draft.title(), "Draft <&> \"A\"");
        assert_eq!(draft.text, "select 'Ålesund';\r\n");
        assert_eq!(draft.caret_column, Some(8));
        assert_eq!(draft.bookmarks, [1]);
        assert_eq!(draft.numbered_bookmarks[9], Some(1));
        assert!(draft.numbered_bookmarks[..9].iter().all(Option::is_none));
        assert!(draft.encoding == Encoding::Utf16Le && draft.modified);
        Ok(())
    }
}
