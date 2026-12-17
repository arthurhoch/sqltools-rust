pub(crate) mod grid;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

use crate::oracle::{DdlOptions, GridFormat, Profile};

mod line_endings;

pub use line_endings::LineEnding;
pub(crate) use line_endings::prepare_editor_text;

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
    pub caret_column: Option<usize>,
    #[serde(default)]
    pub encoding: Encoding,
    #[serde(default)]
    pub line_ending: LineEnding,
    #[serde(default)]
    pub modified: bool,
    #[serde(default)]
    pub bookmarks: Vec<usize>,
    #[serde(default)]
    pub numbered_bookmarks: [Option<usize>; 10],
    #[serde(default)]
    pub(crate) disk_version: Option<DiskVersion>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct DiskVersion {
    pub(crate) bytes: u64,
    pub(crate) modified: SystemTime,
}

impl DiskVersion {
    pub(crate) fn read(path: &Path) -> io::Result<Self> {
        Self::from_metadata(&fs::metadata(path)?)
    }

    fn from_metadata(metadata: &fs::Metadata) -> io::Result<Self> {
        Ok(Self {
            bytes: metadata.len(),
            modified: metadata.modified()?,
        })
    }
}

impl Worksheet {
    pub fn new(text: String) -> Self {
        let (text, line_ending) = prepare_editor_text(text);
        Self {
            modified: !text.is_empty(),
            text,
            path: None,
            label: None,
            caret_line: None,
            caret_column: None,
            encoding: Encoding::Utf8,
            line_ending,
            bookmarks: Vec::new(),
            numbered_bookmarks: [None; 10],
            disk_version: None,
        }
    }

    pub fn open(path: PathBuf) -> io::Result<Self> {
        let mut file = File::open(&path)?;
        let disk_version = DiskVersion::from_metadata(&file.metadata()?).ok();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes)?;
        let (text, encoding) = decode_sql(bytes)?;
        let (text, line_ending) = prepare_editor_text(text);
        Ok(Self {
            text,
            path: Some(path),
            label: None,
            caret_line: None,
            caret_column: None,
            encoding,
            line_ending,
            modified: false,
            bookmarks: Vec::new(),
            numbered_bookmarks: [None; 10],
            disk_version,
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
        if self.path.as_ref() == Some(&path)
            && let Some(expected) = self.disk_version
            && DiskVersion::read(&path).ok() != Some(expected)
        {
            return Err(io::Error::other(
                "The file changed on disk. Reload it or save the worksheet under a new name.",
            ));
        }
        self.save_as(path)
    }

    pub(crate) fn save_as(&mut self, path: PathBuf) -> io::Result<()> {
        if fs::metadata(&path).is_ok_and(|file| file.permissions().readonly()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The destination file is read-only.",
            ));
        }
        let content = self.saved_text();
        let text = content.as_bytes();
        let encoded = match self.encoding {
            Encoding::Utf8 => std::borrow::Cow::Borrowed(text),
            Encoding::Utf8Bom => std::borrow::Cow::Owned([b"\xef\xbb\xbf", text].concat()),
            Encoding::Windows1252 => {
                let (bytes, _, replacements) = encoding_rs::WINDOWS_1252.encode(&content);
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
                for word in content.encode_utf16() {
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
        self.disk_version = DiskVersion::read(&path).ok();
        self.path = Some(path);
        self.modified = false;
        Ok(())
    }

    pub(crate) fn saved_text(&self) -> std::borrow::Cow<'_, str> {
        self.line_ending.render(&self.text)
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
    pub connect_timeout_seconds: u64,
    pub idle_probe_timeout_ms: u64,
    pub editor_size: f32,
    pub use_dbms_output: bool,
    pub session_statistics: bool,
    pub(crate) remember_connection_passwords: bool,
    pub(crate) statistics_display: StatisticsDisplay,
    pub halt_on_error: bool,
    pub dark_mode: bool,
    pub ruler: bool,
    pub column_marker: bool,
    pub line_numbers: bool,
    pub(crate) visible_spaces: bool,
    pub(crate) indent_guides: bool,
    pub(crate) syntax_gutter: bool,
    pub show_file_toolbar: bool,
    pub show_sql_toolbar: bool,
    pub show_connection_toolbar: bool,
    pub show_status_bar: bool,
    pub(crate) classic_layout: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) favorite_folders: Vec<PathBuf>,
    pub(crate) git_context_menu: bool,
    pub(crate) svn_context_menu: bool,
    pub(crate) keymap_text: Option<String>,
    pub(crate) grid: grid::GridSettings,
    pub grid_output_format: GridFormat,
    pub grid_output_headers: bool,
    pub(crate) plan_text: bool,
    pub formatting: crate::script::FormatOptions,
    pub(crate) extraction: DdlOptions,
    pub(crate) printing: crate::printing::PrintSettings,
    pub(crate) split_lines: SplitLineOptions,
    pub auto_close: bool,
    pub auto_surround: bool,
    pub autosave: bool,
    pub keep_history: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            row_limit: 1_000,
            timeout_seconds: 30,
            connect_timeout_seconds: 8,
            idle_probe_timeout_ms: 750,
            editor_size: 12.0,
            use_dbms_output: false,
            session_statistics: false,
            remember_connection_passwords: true,
            statistics_display: StatisticsDisplay::default(),
            halt_on_error: true,
            dark_mode: false,
            ruler: true,
            column_marker: true,
            line_numbers: true,
            visible_spaces: false,
            indent_guides: true,
            syntax_gutter: true,
            show_file_toolbar: true,
            show_sql_toolbar: true,
            show_connection_toolbar: true,
            show_status_bar: true,
            classic_layout: false,
            favorite_folders: Vec::new(),
            git_context_menu: true,
            svn_context_menu: true,
            keymap_text: None,
            grid: Default::default(),
            grid_output_format: GridFormat::default(),
            grid_output_headers: true,
            plan_text: false,
            formatting: crate::script::FormatOptions::default(),
            extraction: DdlOptions::default(),
            printing: crate::printing::PrintSettings::default(),
            split_lines: SplitLineOptions::default(),
            auto_close: true,
            auto_surround: true,
            autosave: true,
            keep_history: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum StatisticPreset {
    #[default]
    Classic,
    Available,
    Custom,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct StatisticsDisplay {
    pub preset: StatisticPreset,
    pub names: Vec<String>,
    pub changes_only: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct SplitLineOptions {
    pub left: usize,
    pub right: usize,
    pub advanced: bool,
    pub break_after: String,
    pub ignore_between: String,
    pub preserve_between: String,
}

impl Default for SplitLineOptions {
    fn default() -> Self {
        Self {
            left: 1,
            right: 80,
            advanced: false,
            break_after: ",".into(),
            ignore_between: "()".into(),
            preserve_between: "''".into(),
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
    pub(crate) profile_passwords: std::collections::BTreeMap<String, String>,
    pub(crate) profile_activity: std::collections::BTreeMap<String, ProfileActivity>,
    pub settings: Settings,
    pub recent: Vec<PathBuf>,
    pub recent_workspaces: Vec<PathBuf>,
    pub history: Vec<HistoryItem>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct ProfileActivity {
    pub count: u64,
    pub last_used: String,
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
        Self::decode(path, &data)
    }

    pub(crate) fn clipboard_text(&self) -> io::Result<String> {
        let mut records = Vec::new();
        crate::legacy::write_workspace(self, None, &mut records)?;
        if records.contains(&0) {
            // Windows clipboard text is terminated by NUL.
            return serde_json::to_string(self).map_err(io::Error::other);
        }
        String::from_utf8(records).map_err(io::Error::other)
    }

    pub(crate) fn from_clipboard(text: &str) -> io::Result<Self> {
        Self::decode(Path::new(""), text.as_bytes())
    }

    fn decode(path: &Path, data: &[u8]) -> io::Result<Self> {
        if data.starts_with(crate::legacy::WORKSPACE_SIGNATURE) {
            return crate::legacy::read_workspace(path, data);
        }
        let json = std::str::from_utf8(data).map_err(io::Error::other)?;
        Self::from_json(json)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if crate::legacy::legacy_workspace(path) {
            write_atomic_with(path, |file| {
                crate::legacy::write_workspace(self, Some(path), file)
            })
        } else {
            save_json(path, self)
        }
    }
}

pub(crate) struct OpenWorkspace {
    path: PathBuf,
    _lock: File,
}

impl OpenWorkspace {
    pub(crate) fn open(path: PathBuf) -> io::Result<Self> {
        let path = path.canonicalize().unwrap_or(path);
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("Choose a workspace file."))?;
        let mut lock_name = std::ffi::OsString::from(".");
        lock_name.push(name);
        lock_name.push(".lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_file_name(lock_name))?;
        lock.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                "This workspace is open in another SQLTools window.",
            ),
            fs::TryLockError::Error(error) => error,
        })?;
        Ok(Self { path, _lock: lock })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

pub(crate) fn open_recovery(directory: &Path) -> io::Result<OpenWorkspace> {
    fs::create_dir_all(directory)?;
    let primary = directory.join("autosave.json");
    let mut existing: Vec<_> = fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            if !(name == "autosave.json"
                || name.starts_with("autosave-") && name.ends_with(".json"))
            {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            metadata
                .is_file()
                .then_some((metadata.modified().ok(), entry.path()))
        })
        .collect();
    existing.sort_unstable();
    for (_, path) in existing.into_iter().rev() {
        match OpenWorkspace::open(path) {
            Ok(file) => return Ok(file),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
    }
    match OpenWorkspace::open(primary) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            let name = format!("autosave-{}.json", uuid::Uuid::new_v4().simple());
            OpenWorkspace::open(directory.join(name))
        }
        Err(error) => Err(error),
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

pub(crate) fn position_offset(text: &str, line: usize, column: usize) -> usize {
    let start = if line > 1 {
        match text.match_indices('\n').nth(line - 2) {
            Some((offset, _)) => offset + 1,
            None => return text.len(),
        }
    } else {
        0
    };
    let line = text[start..]
        .split_once('\n')
        .map_or(&text[start..], |(line, _)| line);
    let line = line.trim_end_matches('\r');
    start + crate::script::char_to_byte(line, column.saturating_sub(1))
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
    write_atomic_with(path, |file| {
        let mut writer = io::BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, value)?;
        writer.flush()
    })
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, |file| file.write_all(bytes))
}

fn write_atomic_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    write_atomic_checked(path, write, || Ok(()))
}

pub(crate) fn write_atomic_checked<E: From<io::Error>>(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<(), E>,
    before_replace: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    let destination = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_symlink() => path.canonicalize()?,
        Ok(_) => path.to_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error.into()),
    };
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    write(file.as_file_mut())?;
    if let Ok(metadata) = fs::metadata(&destination)
        && metadata.is_file()
    {
        file.as_file().set_permissions(metadata.permissions())?;
    }
    file.as_file().sync_all()?;
    before_replace()?;
    file.persist(destination).map_err(|error| error.error)?;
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
    fn settings_saved_before_the_idle_check_keep_the_default_probe_timeout() {
        let settings: Settings = serde_json::from_str(r#"{"timeout_seconds": 60}"#).unwrap();

        assert_eq!(settings.timeout_seconds, 60);
        assert_eq!(settings.idle_probe_timeout_ms, 750);
    }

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
    fn worksheet_file_formats_round_trip_without_changing_lines_in_the_editor() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let text = "select 'ação'\n\nfrom dual;\n";
        for (index, (ending, delimiter)) in [
            (LineEnding::Windows, "\r\n"),
            (LineEnding::Unix, "\n"),
            (LineEnding::LegacySqlTools, "\n\r"),
            (LineEnding::ClassicMac, "\r"),
        ]
        .into_iter()
        .enumerate()
        {
            let path = directory.path().join(format!("line-endings-{index}.sql"));
            let mut worksheet = Worksheet::new(text.into());
            worksheet.encoding = Encoding::Utf16Le;
            worksheet.line_ending = ending;
            worksheet.save(path.clone())?;

            let (raw, encoding) = decode_sql(fs::read(&path)?)?;
            assert!(encoding == Encoding::Utf16Le);
            assert_eq!(raw, text.replace('\n', delimiter));
            let opened = Worksheet::open(path)?;
            assert_eq!(opened.line_ending, ending);
            assert_eq!(
                opened.text.lines().collect::<Vec<_>>(),
                text.lines().collect::<Vec<_>>()
            );
        }
        let path = directory.path().join("mixed.sql");
        let mixed = "select\n\r\n'ação'\r\nfrom dual;\n";
        fs::write(&path, mixed)?;
        let mut mixed_sheet = Worksheet::open(path.clone())?;
        assert_eq!(mixed_sheet.line_ending, LineEnding::Preserve);
        mixed_sheet.save(path.clone())?;
        assert_eq!(fs::read_to_string(path)?, mixed);
        Ok(())
    }

    #[test]
    fn legacy_snapshot_keeps_the_line_format_including_empty_worksheets() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("line-endings.oe-snapshot");
        let mut draft = Worksheet::new("PROMPT a\n\nPROMPT b\n".into());
        draft.line_ending = LineEnding::LegacySqlTools;
        draft.caret_line = Some(3);
        let mut empty = Worksheet::new(String::new());
        empty.line_ending = LineEnding::ClassicMac;
        Workspace::new(0, vec![draft, empty]).save(&path)?;
        let snapshot = Workspace::load(&path)?;
        assert_eq!(snapshot.worksheets[0].text, "PROMPT a\n\nPROMPT b\n");
        assert_eq!(snapshot.worksheets[0].caret_line, Some(3));
        assert_eq!(
            snapshot.worksheets[0].line_ending,
            LineEnding::LegacySqlTools
        );
        assert!(snapshot.worksheets[1].text.is_empty());
        assert_eq!(snapshot.worksheets[1].line_ending, LineEnding::ClassicMac);
        Ok(())
    }

    #[test]
    fn workspace_clipboard_round_trips_legacy_records_and_previous_json() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().canonicalize()?;
        let saved = path.join("saved.sql");
        let deleted = path.join("deleted.sql");
        fs::write(&saved, "SELECT 1 FROM dual;\n")?;
        fs::write(&deleted, "-- only editor copy\n")?;
        let opened = Worksheet::open(saved.clone())?;
        let orphan = Worksheet::open(deleted.clone())?;
        fs::remove_file(deleted)?;
        let mut draft = Worksheet::new("PROMPT Café\r\n".into());
        draft.caret_line = Some(1);
        draft.caret_column = Some(7);
        let workspace = Workspace::new(2, vec![opened, orphan, draft]);

        let copied = workspace.clipboard_text()?;
        assert!(
            copied
                .as_bytes()
                .starts_with(crate::legacy::WORKSPACE_SIGNATURE)
        );
        assert_eq!(copied.matches("{DAT}").count(), 2);
        let pasted = Workspace::from_clipboard(&copied)?;
        assert_eq!(pasted.active, 2);
        assert_eq!(pasted.worksheets[0].path.as_deref(), Some(saved.as_path()));
        assert_eq!(pasted.worksheets[0].text, "SELECT 1 FROM dual;\n");
        assert!(pasted.worksheets[1].modified);
        assert!(pasted.worksheets[1].path.is_none());
        assert_eq!(pasted.worksheets[1].text, "-- only editor copy\n");
        assert_eq!(pasted.worksheets[2].text, "PROMPT Café\r\n");
        assert_eq!(pasted.worksheets[2].caret_column, Some(7));

        let old = serde_json::to_string(&workspace)?;
        assert_eq!(Workspace::from_clipboard(&old)?.active, 2);
        let workspace = Workspace::new(0, vec![Worksheet::new("a\0b".into())]);
        let copied = workspace.clipboard_text()?;
        assert!(!copied.contains('\0'));
        assert_eq!(
            Workspace::from_clipboard(&copied)?.worksheets[0].text,
            "a\0b"
        );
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

    #[test]
    fn saving_after_an_external_edit_preserves_both_versions() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let original = directory.path().join("original.sql");
        let copy = directory.path().join("draft.sql");
        fs::write(&original, "select 1;")?;
        let mut worksheet = Worksheet::open(original.clone())?;
        worksheet.text = "select 2;".into();
        worksheet.modified = true;
        fs::write(&original, "select 3; -- external edit")?;
        assert!(worksheet.save(original.clone()).is_err());
        assert_eq!(fs::read_to_string(&original)?, "select 3; -- external edit");
        assert!(worksheet.modified);
        worksheet.save(copy.clone())?;
        assert_eq!(fs::read_to_string(copy)?, "select 2;");
        Ok(())
    }

    #[test]
    fn active_workspace_lock_survives_an_atomic_save() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("work.oe-workspace");
        let writer = OpenWorkspace::open(path.clone())?;
        Workspace::new(0, vec![Worksheet::new(String::new())]).save(&path)?;
        assert!(
            matches!(OpenWorkspace::open(path.clone()), Err(error) if error.kind() == io::ErrorKind::WouldBlock)
        );
        drop(writer);
        assert!(OpenWorkspace::open(path).is_ok());
        Ok(())
    }

    #[test]
    fn simultaneous_instances_use_separate_recovery_files() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let first = open_recovery(directory.path())?;
        let second = open_recovery(directory.path())?;
        assert_ne!(first.path(), second.path());
        Workspace::new(0, vec![Worksheet::new("first draft".into())]).save(first.path())?;
        Workspace::new(0, vec![Worksheet::new("second draft".into())]).save(second.path())?;
        assert_eq!(
            Workspace::load(first.path())?.worksheets[0].text,
            "first draft"
        );
        assert_eq!(
            Workspace::load(second.path())?.worksheets[0].text,
            "second draft"
        );
        Ok(())
    }
}
