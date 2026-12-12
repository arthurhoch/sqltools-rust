use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

use eframe::egui::{self, Context, Ui};

use crate::workspace::Settings;

use super::App;

const MAX_OUTPUT_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Repository {
    Git,
    Svn,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Status,
    Diff,
    Log,
    Blame,
    Browse,
    Add,
    Commit,
    Update,
    Revert,
}

pub(super) struct Request {
    pub repo: Repository,
    pub operation: Operation,
    path: PathBuf,
    root: PathBuf,
}

pub(super) type Pending = Receiver<io::Result<Option<(String, String)>>>;

impl App {
    pub(super) fn run_source_control(&mut self, context: &Context, request: Request) {
        if self.source_control_job.is_some() {
            self.notice("A source control command is already running.");
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let wake = context.clone();
        match thread::Builder::new()
            .name("sqltools-source-control".into())
            .spawn(move || {
                let _ = sender.send(request.run());
                wake.request_repaint();
            }) {
            Ok(_) => {
                self.notice("Opening source control command…");
                self.source_control_job = Some(receiver);
            }
            Err(error) => self.notice(format!("Could not start a source control command. {error}")),
        }
    }

    pub(super) fn collect_source_control(&mut self) {
        let Some(receiver) = &self.source_control_job else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other("The source control worker stopped."))
            }
        };
        self.source_control_job = None;
        match result {
            Ok(Some((title, content))) => self.new_document(content, Some(title)),
            Ok(None) => self.notice("Source control command opened."),
            Err(error) => self.notice(format!("Source control command failed. {error}")),
        }
    }
}

impl Request {
    pub(super) fn for_path(
        settings: &Settings,
        path: &Path,
        repo: Repository,
        operation: Operation,
    ) -> Option<Self> {
        if !path.exists() || !repo.enabled(settings) {
            return None;
        }
        let root = repo.root(path)?.to_path_buf();
        Some(Self {
            repo,
            operation,
            path: path.to_path_buf(),
            root,
        })
    }

    fn run(&self) -> io::Result<Option<(String, String)>> {
        if let Some(program) = self.repo.tortoise_program() {
            let mut child = tortoise_command(&program, self.repo, self.operation, &self.path)
                .current_dir(&self.root)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(None);
        }
        let output = captured_output(self.command()?)?;
        let title = format!("{} {}", self.repo.label(), self.operation.label(self.repo));
        let text = if output.is_empty() {
            "No changes to display.\n".to_owned()
        } else {
            String::from_utf8_lossy(&output).into_owned()
        };
        Ok(Some((title, text)))
    }

    fn command(&self) -> io::Result<Command> {
        let path = self.path.strip_prefix(&self.root).unwrap_or(&self.path);
        let path = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        let mut cmd = match self.repo {
            Repository::Git => {
                let mut cmd = Command::new("git");
                cmd.args(["--no-pager", "--literal-pathspecs"])
                    .env("GIT_OPTIONAL_LOCKS", "0")
                    .env("GIT_TERMINAL_PROMPT", "0");
                match self.operation {
                    Operation::Status => cmd.args(["status", "--short"]),
                    Operation::Diff => cmd.args(["diff", "--no-ext-diff", "--no-textconv", "HEAD"]),
                    Operation::Log => cmd.args(["log", "-n", "100", "--date=iso", "--oneline"]),
                    Operation::Blame => cmd.args(["blame", "--no-progress"]),
                    _ => return Err(io::Error::other("This command requires TortoiseGit.")),
                };
                cmd
            }
            Repository::Svn => {
                let mut cmd = Command::new("svn");
                cmd.arg("--non-interactive");
                match self.operation {
                    Operation::Status => cmd.arg("status"),
                    Operation::Diff => cmd.args(["diff", "--internal-diff"]),
                    Operation::Log => cmd.args(["log", "--limit", "100"]),
                    Operation::Blame => cmd.arg("blame"),
                    _ => return Err(io::Error::other("This command requires TortoiseSVN.")),
                };
                cmd
            }
        };
        if matches!(self.repo, Repository::Svn) {
            let mut pegged = OsString::from(path.as_os_str());
            pegged.push("@");
            cmd.args([OsStr::new("--"), &pegged]);
        } else {
            cmd.arg("--").arg(path);
        }
        cmd.current_dir(&self.root);
        Ok(cmd)
    }
}

fn captured_output(mut command: Command) -> io::Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let pipe = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Output unavailable."))?;
    let mut output = Vec::new();
    let read = pipe.take(MAX_OUTPUT_BYTES + 1).read_to_end(&mut output);
    let limited = output.len() as u64 > MAX_OUTPUT_BYTES;
    if read.is_err() || limited {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    if limited {
        return Err(io::Error::other(
            "The output exceeds 2 MiB. Select a smaller path.",
        ));
    }
    if !status.success() {
        return Err(io::Error::other(format!(
            "The source control client returned {status}."
        )));
    }
    Ok(output)
}

impl Repository {
    fn enabled(self, settings: &Settings) -> bool {
        match self {
            Self::Git => settings.git_context_menu,
            Self::Svn => settings.svn_context_menu,
        }
    }

    fn root(self, path: &Path) -> Option<&Path> {
        let marker = match self {
            Self::Git => ".git",
            Self::Svn => ".svn",
        };
        path.ancestors()
            .find(|ancestor| ancestor.join(marker).exists())
    }

    fn label(self) -> &'static str {
        match self {
            Self::Git => "Git",
            Self::Svn => "Subversion",
        }
    }

    #[cfg(windows)]
    fn tortoise_program(self) -> Option<PathBuf> {
        let relative = match self {
            Self::Git => "TortoiseGit/bin/TortoiseGitProc.exe",
            Self::Svn => "TortoiseSVN/bin/TortoiseProc.exe",
        };
        ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(|base| PathBuf::from(base).join(relative))
            .find(|candidate| candidate.is_file())
    }

    #[cfg(not(windows))]
    fn tortoise_program(self) -> Option<PathBuf> {
        None
    }
}

impl Operation {
    fn label(self, repo: Repository) -> &'static str {
        match self {
            Self::Status => "Check for Modifications",
            Self::Diff => "Diff",
            Self::Log => "Show Log",
            Self::Blame => "Blame",
            Self::Browse => "Repository Browser",
            Self::Add => "Add…",
            Self::Commit => "Commit…",
            Self::Update if matches!(repo, Repository::Git) => "Pull…",
            Self::Update => "Update…",
            Self::Revert => "Revert…",
        }
    }
}

fn tortoise_command(
    program: &Path,
    repo: Repository,
    operation: Operation,
    path: &Path,
) -> Command {
    let operation = match operation {
        Operation::Status => "repostatus",
        Operation::Diff => "diff",
        Operation::Log => "log",
        Operation::Blame => "blame",
        Operation::Browse => "repobrowser",
        Operation::Add => "add",
        Operation::Commit => "commit",
        Operation::Update if matches!(repo, Repository::Git) => "pull",
        Operation::Update => "update",
        Operation::Revert => "revert",
    };
    let mut path_argument = OsString::from("/path:");
    path_argument.push(path.as_os_str());
    let mut command = Command::new(program);
    command
        .arg(format!("/command:{operation}"))
        .arg(path_argument);
    command
}

pub(super) fn menu(ui: &mut Ui, path: &Path, settings: &Settings) -> Option<Request> {
    let mut selected = None;
    if !path.exists() {
        return None;
    }
    for repo in [Repository::Git, Repository::Svn] {
        let Some(root) = repo.root(path).filter(|_| repo.enabled(settings)) else {
            continue;
        };
        let gui = repo.tortoise_program().is_some();
        let title = match (repo, gui) {
            (Repository::Git, true) => "TortoiseGit",
            (Repository::Svn, true) => "TortoiseSVN",
            _ => repo.label(),
        };
        ui.menu_button(title, |ui| {
            let basic = [
                Operation::Status,
                Operation::Diff,
                Operation::Log,
                Operation::Blame,
            ];
            let extra = [
                Operation::Browse,
                Operation::Add,
                Operation::Commit,
                Operation::Update,
                Operation::Revert,
            ];
            for operation in basic.into_iter().chain(extra.into_iter().filter(|_| gui)) {
                let enabled = !matches!(operation, Operation::Blame) || path.is_file();
                if ui
                    .add_enabled(enabled, egui::Button::new(operation.label(repo)))
                    .clicked()
                {
                    selected = Some(Request {
                        repo,
                        operation,
                        path: path.to_path_buf(),
                        root: root.to_path_buf(),
                    });
                    ui.close();
                }
            }
        });
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tortoise_paths_are_single_arguments_and_svn_disambiguates_at_signs() {
        let path = Path::new("folder/quote@ name.sql");
        let command = tortoise_command(
            Path::new("repo-client"),
            Repository::Git,
            Operation::Log,
            path,
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["/command:log", "/path:folder/quote@ name.sql"]
        );
        let request = Request {
            repo: Repository::Svn,
            operation: Operation::Diff,
            path: PathBuf::from("folder/-@ name.sql"),
            root: PathBuf::from("folder"),
        };
        let command = request.command().unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--non-interactive",
                "diff",
                "--internal-diff",
                "--",
                "-@ name.sql@"
            ]
        );
    }

    #[test]
    fn detects_worktrees_and_respects_context_menu_setting() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(".git"), "gitdir: somewhere").unwrap();
        let file = directory.path().join("file.sql");
        std::fs::write(&file, "select 1;").unwrap();
        assert!(
            Request::for_path(
                &Settings::default(),
                &file,
                Repository::Git,
                Operation::Status
            )
            .is_some()
        );
        assert!(
            Request::for_path(
                &Settings {
                    git_context_menu: false,
                    ..Settings::default()
                },
                &file,
                Repository::Git,
                Operation::Status
            )
            .is_none()
        );
    }
}
