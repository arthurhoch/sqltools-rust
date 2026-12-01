use std::{
    io,
    path::{Path, PathBuf},
};

use roxmltree::{Document, Node};

use crate::{
    oracle::{Profile, Role, Target},
    workspace::{Worksheet, Workspace, decode_sql, read_sql},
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
        let saved_path = meta.attribute("path").unwrap_or_default();
        let path = legacy_path(base, saved_path);
        let is_active = meta.attribute("active") == Some("1");
        let modified = meta.attribute("modified") == Some("1");
        let title = meta
            .attribute("title")
            .filter(|title| !title.is_empty())
            .map(ToOwned::to_owned);
        let caret_line = meta
            .children()
            .find(|node| node.has_tag_name("View"))
            .and_then(|node| number(node, "pos_line"))
            .and_then(|line| line.checked_add(1));
        let mut bookmarks: Vec<_> = meta
            .children()
            .filter(|node| node.has_tag_name("Bookmarks") || node.has_tag_name("RandomBookmark"))
            .flat_map(|node| {
                node.children()
                    .filter(|child| child.has_tag_name("Bookmark"))
            })
            .filter_map(|bookmark| number(bookmark, "line").and_then(|line| line.checked_add(1)))
            .collect();
        bookmarks.sort_unstable();
        bookmarks.dedup();

        next = records.read()?;
        let disk = path
            .as_deref()
            .filter(|path| path.is_file())
            .and_then(|path| read_sql(path).ok());
        let (text, encoding, file_path, modified) = if next.0 == RecordKind::Data {
            let (text, encoding) = decode_sql(next.1.to_vec())?;
            next = records.read()?;
            if path.is_some() && disk.is_none() {
                (text, encoding, None, true)
            } else {
                (
                    text,
                    disk.map_or(encoding, |(_, encoding)| encoding),
                    path,
                    modified,
                )
            }
        } else if let Some((text, encoding)) = disk {
            (text, encoding, path, false)
        } else if !saved_path.is_empty() {
            let path = saved_path.replace(['\r', '\n'], " ");
            (
                format!("-- Locate the original worksheet: {path}\n"),
                Default::default(),
                None,
                false,
            )
        } else {
            (String::new(), Default::default(), None, false)
        };
        if is_active {
            active = worksheets.len();
        }
        worksheets.push(Worksheet {
            text,
            path: file_path,
            label: title,
            caret_line,
            encoding,
            modified,
            bookmarks,
        });
    }
    Ok(Workspace::new(active, worksheets))
}

fn legacy_path(base: &Path, value: &str) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value.replace('\\', "/"));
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
}
