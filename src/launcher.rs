use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use crate::workspace;

const FILE_NAME: &str = "sqlt-launcher.xml";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) programs: Vec<Program>,
    pub(crate) default_id: String,
    pub(crate) detailed_labels: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Program {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) executable: String,
    pub(crate) oracle_bin_path: Option<String>,
    pub(crate) oracle_home: Option<String>,
    pub(crate) tns_admin: Option<String>,
    pub(crate) nls_lang: Option<String>,
}

pub(crate) fn default_path() -> PathBuf {
    let current = env::current_dir().ok();
    let executable = env::current_exe().ok();
    let config = workspace::config_directory();
    find_config(
        current.as_deref(),
        executable.as_deref().and_then(Path::parent),
        config.as_deref(),
    )
}

fn find_config(
    current: Option<&Path>,
    executable: Option<&Path>,
    config: Option<&Path>,
) -> PathBuf {
    [current, executable, config]
        .into_iter()
        .flatten()
        .map(|directory| directory.join(FILE_NAME))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| {
            config
                .or(current)
                .unwrap_or_else(|| Path::new("."))
                .join(FILE_NAME)
        })
}

impl Config {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        let (text, _) = workspace::decode_sql(fs::read(path)?)?;
        Self::parse(&text)
    }

    fn parse(text: &str) -> io::Result<Self> {
        let xml = roxmltree::Document::parse(text).map_err(io::Error::other)?;
        let root = xml.root_element();
        if !root.has_tag_name("programs") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Expected a <programs> element.",
            ));
        }
        let programs = root
            .children()
            .filter(|node| node.has_tag_name("program"))
            .map(|node| Program {
                id: node.attribute("id").unwrap_or_default().into(),
                name: node.attribute("name").unwrap_or("Unnamed").into(),
                executable: node.attribute("executable").unwrap_or_default().into(),
                oracle_bin_path: node.attribute("oracle_bin_path").map(str::to_owned),
                oracle_home: node.attribute("oracle_home").map(str::to_owned),
                tns_admin: node.attribute("tns_admin").map(str::to_owned),
                nls_lang: node.attribute("nls_lang").map(str::to_owned),
            })
            .collect();
        Ok(Self {
            programs,
            default_id: root.attribute("default").unwrap_or_default().into(),
            detailed_labels: root.attribute("detailed_labels") == Some("1"),
        })
    }

    pub(crate) fn default_program(&self) -> Option<&Program> {
        if self.default_id.is_empty() {
            return None;
        }
        self.programs
            .iter()
            .find(|program| program.id == self.default_id)
    }

    pub(crate) fn new_program(&self) -> Program {
        let next = self
            .programs
            .iter()
            .filter_map(|program| program.id.parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        let id = next.checked_add(1).unwrap_or_else(|| {
            (1..)
                .find(|number: &u64| {
                    self.programs
                        .iter()
                        .all(|program| program.id != number.to_string())
                })
                .unwrap_or(1)
        });
        Program {
            id: id.to_string(),
            name: "New Program".into(),
            ..Program::default()
        }
    }

    pub(crate) fn save(&self, path: &Path, backup: bool) -> io::Result<()> {
        let text = self.xml()?;
        if backup {
            match fs::read(path) {
                Ok(previous) => {
                    let mut backup_path = path.as_os_str().to_owned();
                    backup_path.push(".bak");
                    workspace::write_atomic(Path::new(&backup_path), &previous)?;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        workspace::write_atomic(path, text.as_bytes())
    }

    fn xml(&self) -> io::Result<String> {
        let mut text = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<programs");
        attribute(&mut text, "default", &self.default_id)?;
        attribute(
            &mut text,
            "detailed_labels",
            if self.detailed_labels { "1" } else { "0" },
        )?;
        text.push_str(">\n");
        for program in &self.programs {
            text.push_str("    <program");
            if !program.id.is_empty() {
                attribute(&mut text, "id", &program.id)?;
            }
            attribute(&mut text, "name", &program.name)?;
            attribute(&mut text, "executable", &program.executable)?;
            for (key, value) in [
                ("oracle_bin_path", program.oracle_bin_path.as_ref()),
                ("oracle_home", program.oracle_home.as_ref()),
                ("tns_admin", program.tns_admin.as_ref()),
                ("nls_lang", program.nls_lang.as_ref()),
            ] {
                if let Some(value) = value {
                    attribute(&mut text, key, value)?;
                }
            }
            text.push_str(" />\n");
        }
        text.push_str("</programs>\n");
        Ok(text)
    }
}

impl Program {
    pub(crate) fn label(&self, detailed: bool) -> String {
        let mut label = if self.name.is_empty() {
            "Unnamed".to_owned()
        } else {
            self.name.clone()
        };
        if detailed {
            for (key, value) in [
                ("ORACLE_HOME", self.oracle_home.as_ref()),
                ("TNS_ADMIN", self.tns_admin.as_ref()),
                ("ORACLE_BIN_PATH", self.oracle_bin_path.as_ref()),
            ] {
                if let Some(value) = value {
                    label.push('\n');
                    label.push_str(key);
                    label.push('=');
                    label.push_str(value);
                }
            }
        }
        label
    }

    pub(crate) fn command(&self, forwarded: &[OsString]) -> io::Result<Command> {
        self.command_with_path(forwarded, env::var_os("PATH").as_deref())
    }

    fn command_with_path(
        &self,
        forwarded: &[OsString],
        path: Option<&OsStr>,
    ) -> io::Result<Command> {
        let executable = self.executable.trim();
        let (program, configured_args) = if executable.starts_with('"') {
            let mut values = quoted_command(executable)?.into_iter();
            (
                values.next().unwrap_or_default(),
                values.collect::<Vec<_>>(),
            )
        } else {
            (executable.to_owned(), Vec::new())
        };
        if program.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "An executable is required.",
            ));
        }
        if cfg!(windows)
            && Path::new(&program)
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
                })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a Windows executable file.",
            ));
        }
        let mut command = Command::new(program);
        command.args(configured_args).args(forwarded);
        for (key, value) in [
            ("ORACLE_HOME", self.oracle_home.as_ref()),
            ("TNS_ADMIN", self.tns_admin.as_ref()),
            ("NLS_LANG", self.nls_lang.as_ref()),
        ] {
            if let Some(value) = value {
                command.env(key, value);
            }
        }
        if let Some(directory) = &self.oracle_bin_path {
            let paths = std::iter::once(PathBuf::from(directory))
                .chain(path.into_iter().flat_map(env::split_paths));
            command.env("PATH", env::join_paths(paths).map_err(io::Error::other)?);
        }
        Ok(command)
    }
}

fn quoted_command(text: &str) -> io::Result<Vec<String>> {
    let mut remaining = text.chars().peekable();
    let mut arguments = Vec::new();
    while remaining.peek().is_some() {
        while remaining
            .next_if(|character| character.is_whitespace())
            .is_some()
        {}
        if remaining.peek().is_none() {
            break;
        }
        let mut quoted = false;
        let mut argument = String::new();
        while let Some(&character) = remaining.peek() {
            if character.is_whitespace() && !quoted {
                break;
            }
            let mut slashes = 0;
            while remaining.next_if_eq(&'\\').is_some() {
                slashes += 1;
            }
            if remaining.next_if_eq(&'"').is_some() {
                argument.extend(std::iter::repeat_n('\\', slashes / 2));
                if slashes % 2 == 0 {
                    quoted = !quoted;
                } else {
                    argument.push('"');
                }
            } else {
                argument.extend(std::iter::repeat_n('\\', slashes));
                if let Some(c) = remaining.next_if(|c| quoted || !c.is_whitespace()) {
                    argument.push(c);
                }
            }
        }
        if quoted {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "An executable argument has an unclosed quote.",
            ));
        }
        arguments.push(argument);
    }
    Ok(arguments)
}

fn attribute(output: &mut String, key: &str, value: &str) -> io::Result<()> {
    output.push(' ');
    output.push_str(key);
    output.push_str("=\"");
    for character in value.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\t' => output.push_str("&#9;"),
            '\r' => output.push_str("&#13;"),
            '\n' => output.push_str("&#10;"),
            character if character < ' ' || matches!(character, '\u{fffe}' | '\u{ffff}') => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "A launch configuration contains a character unsupported by XML.",
                ));
            }
            character => output.push(character),
        }
    }
    output.push('"');
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"<?xml version="1.0" encoding="us-ascii"?>
<programs default="choice-two" detailed_labels="1">
    <program name="No ID" executable="./path with spaces/program" />
    <program id="choice-two" name="Example &amp; Labels" executable="./example"
        oracle_bin_path="client-bin" oracle_home="example-home" tns_admin="tns-dir" nls_lang="AMERICAN_AMERICA.AL32UTF8" />
    <program id="4" name="Another" executable="./another" />
</programs>"#;

    #[test]
    fn preserves_program_order_default_and_legacy_detailed_labels() -> io::Result<()> {
        let config = Config::parse(EXAMPLE)?;
        assert_eq!(config.programs[0].id, "");
        assert_eq!(config.new_program().id, "5");
        let selected = config.default_program().expect("configured program");
        assert_eq!(selected.label(false), "Example & Labels");
        assert_eq!(
            selected.label(config.detailed_labels),
            "Example & Labels\nORACLE_HOME=example-home\nTNS_ADMIN=tns-dir\nORACLE_BIN_PATH=client-bin"
        );
        assert!(
            Config::parse(
                r#"<programs default="missing"><program name="Alternate" /></programs>"#
            )?
            .default_program()
            .is_none()
        );
        assert!(Config::parse("<invalid />").is_err());
        Ok(())
    }

    #[test]
    fn discovers_and_saves_legacy_xml_without_losing_the_original() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let working = root.path().join("working");
        let executable = root.path().join("installed");
        let config_dir = root.path().join("settings");
        fs::create_dir(&working)?;
        fs::create_dir(&executable)?;
        let locate = || find_config(Some(&working), Some(&executable), Some(&config_dir));
        assert_eq!(locate(), config_dir.join(FILE_NAME));
        let installed = executable.join(FILE_NAME);
        fs::write(&installed, EXAMPLE)?;
        assert_eq!(locate(), installed);
        let current = working.join(FILE_NAME);
        fs::write(&current, EXAMPLE)?;
        assert_eq!(locate(), current);

        let mut config = Config::load(&current)?;
        config.default_id.clear();
        config.programs[0].name = "São <Paulo> \"example\"".into();
        config.programs[0].nls_lang = Some(String::new());
        config.save(&current, true)?;
        assert_eq!(Config::load(&current)?, config);
        let backup = current.with_file_name(format!("{FILE_NAME}.bak"));
        assert_eq!(fs::read_to_string(&backup)?, EXAMPLE);
        config.programs.reverse();
        config.save(&current, false)?;
        assert_eq!(Config::load(&current)?, config);
        assert_eq!(fs::read_to_string(&backup)?, EXAMPLE);
        Ok(())
    }

    #[test]
    fn constructs_a_direct_command_with_literal_arguments_and_child_environment() -> io::Result<()>
    {
        let mut program = Config::parse(EXAMPLE)?.programs.remove(1);
        program.executable =
            r#""./Program Directory/SQLTools" --label "Two words" "" "literal\"quote""#.into();
        let original_path = env::join_paths([Path::new("original-a"), Path::new("original b")])
            .map_err(io::Error::other)?;
        let forwarded = [
            OsString::from("--worksheet"),
            OsString::from("a path;$(unchanged).sql"),
        ];
        let command = program.command_with_path(&forwarded, Some(&original_path))?;
        assert_eq!(
            command.get_program(),
            OsStr::new("./Program Directory/SQLTools")
        );
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "--label",
                "Two words",
                "",
                "literal\"quote",
                "--worksheet",
                "a path;$(unchanged).sql"
            ]
        );
        let value = |name| {
            command
                .get_envs()
                .find_map(|(key, value)| (key == name).then_some(value).flatten())
        };
        let path = env::split_paths(value("PATH").expect("expanded PATH")).collect::<Vec<_>>();
        assert_eq!(
            path,
            [
                PathBuf::from("client-bin"),
                PathBuf::from("original-a"),
                PathBuf::from("original b")
            ]
        );
        assert_eq!(value("ORACLE_HOME"), Some(OsStr::new("example-home")));
        assert_eq!(value("TNS_ADMIN"), Some(OsStr::new("tns-dir")));
        assert_eq!(
            value("NLS_LANG"),
            Some(OsStr::new("AMERICAN_AMERICA.AL32UTF8"))
        );

        let plain = Config::parse(EXAMPLE)?.programs.remove(0);
        let command = plain.command_with_path(&[], None)?;
        assert_eq!(
            command.get_program(),
            OsStr::new("./path with spaces/program")
        );
        assert_eq!(command.get_envs().count(), 0);
        Ok(())
    }

    #[test]
    fn rejects_incomplete_quotes_and_empty_programs_without_dispatch() {
        let mut program = Program::default();
        assert!(program.command_with_path(&[], None).is_err());
        program.executable = "\"unfinished program".into();
        assert!(program.command_with_path(&[], None).is_err());
    }
}
