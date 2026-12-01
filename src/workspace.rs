use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::oracle::Profile;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Worksheet {
    pub text: String,
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub caret_line: Option<usize>,
    #[serde(default)]
    pub encoding: Encoding,
    #[serde(default)]
    pub modified: bool,
    #[serde(default)]
    pub bookmarks: Vec<usize>,
}

impl Worksheet {
    pub fn new(text: String) -> Self {
        Self {
            modified: !text.is_empty(),
            text,
            path: None,
            label: None,
            caret_line: None,
            encoding: Encoding::Utf8,
            bookmarks: Vec::new(),
        }
    }

    pub fn open(path: PathBuf) -> io::Result<Self> {
        let (text, encoding) = read_sql(&path)?;
        Ok(Self {
            text,
            path: Some(path),
            label: None,
            caret_line: None,
            encoding,
            modified: false,
            bookmarks: Vec::new(),
        })
    }

    pub fn title(&self) -> &str {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .or(self.label.as_deref())
            .unwrap_or("Untitled")
    }

    pub fn save(&mut self, path: PathBuf) -> io::Result<()> {
        let text = self.text.as_bytes();
        let encoded = match self.encoding {
            Encoding::Utf8 => std::borrow::Cow::Borrowed(text),
            Encoding::Utf8Bom => std::borrow::Cow::Owned([b"\xef\xbb\xbf", text].concat()),
            Encoding::Windows1252 => {
                let (bytes, _, replacements) = encoding_rs::WINDOWS_1252.encode(&self.text);
                if replacements {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "This text requires a Unicode encoding. Choose UTF-8 or UTF-16 under Text → File Encoding.",
                    ));
                }
                bytes
            }
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let little_endian = self.encoding == Encoding::Utf16Le;
                let mut bytes = if little_endian {
                    vec![255, 254]
                } else {
                    vec![254, 255]
                };
                for word in self.text.encode_utf16() {
                    let word = if little_endian {
                        word.to_le_bytes()
                    } else {
                        word.to_be_bytes()
                    };
                    bytes.extend_from_slice(&word);
                }
                std::borrow::Cow::Owned(bytes)
            }
        };
        write_atomic(&path, &encoded)?;
        self.path = Some(path);
        self.modified = false;
        Ok(())
    }

    pub fn move_to(&mut self, destination: PathBuf) -> io::Result<()> {
        let source = self
            .path
            .as_ref()
            .ok_or_else(|| io::Error::other("Save the worksheet before moving it."))?;
        if source == &destination {
            return Ok(());
        }
        // A hard link provides a no-clobber move on one filesystem.
        fs::hard_link(source, &destination)?;
        if let Err(error) = fs::remove_file(source) {
            let _ = fs::remove_file(&destination);
            return Err(error);
        }
        self.path = Some(destination);
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub row_limit: usize,
    pub timeout_seconds: u64,
    pub editor_size: f32,
    pub use_dbms_output: bool,
    pub session_statistics: bool,
    pub halt_on_error: bool,
    pub dark_mode: bool,
    pub ruler: bool,
    pub column_marker: bool,
    pub line_numbers: bool,
    pub autosave: bool,
    pub keep_history: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            row_limit: 1_000,
            timeout_seconds: 30,
            editor_size: 12.0,
            use_dbms_output: false,
            session_statistics: false,
            halt_on_error: true,
            dark_mode: false,
            ruler: true,
            column_marker: true,
            line_numbers: true,
            autosave: true,
            keep_history: false,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct HistoryItem {
    pub time: String,
    pub sql: String,
    pub summary: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    pub profiles: Vec<Profile>,
    pub settings: Settings,
    pub recent: Vec<PathBuf>,
    pub recent_workspaces: Vec<PathBuf>,
    pub history: Vec<HistoryItem>,
}

#[derive(Deserialize, Serialize)]
pub struct Workspace {
    pub version: u32,
    pub active: usize,
    pub worksheets: Vec<Worksheet>,
}

impl Workspace {
    pub fn new(active: usize, worksheets: Vec<Worksheet>) -> Self {
        Self {
            version: 1,
            active,
            worksheets,
        }
    }

    pub fn from_json(json: &str) -> io::Result<Self> {
        let workspace: Self = serde_json::from_str(json)?;
        if workspace.version != 1 {
            return Err(io::Error::other("Unsupported workspace format."));
        }
        Ok(workspace)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let data = fs::read(path)?;
        if data.starts_with(crate::legacy::WORKSPACE_SIGNATURE) {
            return crate::legacy::read_workspace(path, &data);
        }
        let json = std::str::from_utf8(&data).map_err(io::Error::other)?;
        Self::from_json(json)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        save_json(path, self)
    }
}

pub fn config_directory() -> Option<PathBuf> {
    std::env::var_os("SQLTOOLS_CONFIG_DIR")
        .filter(|directory| !directory.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            directories::ProjectDirs::from("com", "SQLTools", "SQLTools")
                .map(|project| project.config_dir().to_path_buf())
        })
}

pub fn read_sql(path: &Path) -> io::Result<(String, Encoding)> {
    decode_sql(fs::read(path)?)
}

pub(crate) fn decode_sql(bytes: Vec<u8>) -> io::Result<(String, Encoding)> {
    if let Some(bytes) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        return utf8(bytes.to_vec(), Encoding::Utf8Bom);
    }

    let (encoded, encoding) = if let Some(utf16) = bytes.strip_prefix(b"\xff\xfe") {
        (utf16, Encoding::Utf16Le)
    } else if let Some(utf16) = bytes.strip_prefix(b"\xfe\xff") {
        (utf16, Encoding::Utf16Be)
    } else {
        return match String::from_utf8(bytes) {
            Ok(text) => Ok((text, Encoding::Utf8)),
            Err(error) => {
                let bytes = error.into_bytes();
                let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(&bytes);
                Ok((text.into_owned(), Encoding::Windows1252))
            }
        };
    };
    if !encoded.len().is_multiple_of(2) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Incomplete UTF-16 code unit.",
        ));
    }
    let words: Vec<_> = encoded
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&word| {
            if encoding == Encoding::Utf16Le {
                u16::from_le_bytes(word)
            } else {
                u16::from_be_bytes(word)
            }
        })
        .collect();
    String::from_utf16(&words)
        .map(|text| (text, encoding))
        .map_err(io::Error::other)
}

fn utf8(bytes: Vec<u8>, encoding: Encoding) -> io::Result<(String, Encoding)> {
    String::from_utf8(bytes)
        .map(|text| (text, encoding))
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Expected UTF-8 or UTF-16 with BOM.",
            )
        })
}

pub fn save_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value)?)
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let destination = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_symlink() => path.canonicalize()?,
        Ok(_) => path.to_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error),
    };
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    if let Ok(metadata) = fs::metadata(&destination)
        && metadata.is_file()
    {
        file.as_file().set_permissions(metadata.permissions())?;
    }
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(destination)?;
    Ok(())
}

pub fn search_files(root: &Path, pattern: &regex::Regex) -> Vec<(PathBuf, usize, String)> {
    const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
    let mut matches = Vec::new();
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
        })
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if !entry.file_type().is_file()
            || !path.extension().is_some_and(|extension| {
                matches!(
                    extension.to_string_lossy().to_ascii_lowercase().as_str(),
                    "sql"
                        | "pks"
                        | "pkb"
                        | "pls"
                        | "pck"
                        | "prc"
                        | "fnc"
                        | "trg"
                        | "vw"
                        | "ddl"
                        | "txt"
                )
            })
            || !entry
                .metadata()
                .is_ok_and(|metadata| metadata.len() <= MAX_FILE_BYTES)
        {
            continue;
        }
        if let Ok((text, _)) = read_sql(path) {
            for (index, line) in text.lines().enumerate() {
                if pattern.is_match(line) {
                    matches.push((path.to_owned(), index + 1, line.chars().take(500).collect()));
                    if matches.len() == 2_000 {
                        return matches;
                    }
                }
            }
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_round_trip_and_workspace_snapshot_keep_unsaved_text() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("example.sql");
        let mut worksheet = Worksheet::new("SELECT 'São Paulo 🌎' FROM dual;\r\n".into());
        worksheet.encoding = Encoding::Utf16Be;
        worksheet.save(path.clone())?;
        let mut opened = Worksheet::open(path)?;
        assert_eq!(opened.text, worksheet.text);
        assert!(opened.encoding == Encoding::Utf16Be);
        opened.text.push_str("-- unsaved");
        opened.modified = true;
        let snapshot = directory.path().join("workspace.json");
        Workspace::new(0, vec![opened]).save(&snapshot)?;
        let restored = Workspace::load(&snapshot)?;
        assert!(restored.worksheets[0].modified);
        assert!(restored.worksheets[0].text.ends_with("-- unsaved"));
        Ok(())
    }

    #[test]
    fn move_never_replaces_existing_destination() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let original = directory.path().join("original.sql");
        let destination = directory.path().join("exists.sql");
        let mut worksheet = Worksheet::new("SELECT 1 FROM dual;".into());
        worksheet.save(original.clone())?;
        fs::write(&destination, "keep me")?;
        assert!(worksheet.move_to(destination.clone()).is_err());
        assert_eq!(worksheet.path.as_ref(), Some(&original));
        assert_eq!(fs::read_to_string(destination)?, "keep me");
        Ok(())
    }
}
