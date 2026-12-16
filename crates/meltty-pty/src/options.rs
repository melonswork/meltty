//! What to spawn and how: [`SpawnOptions`], [`Program`] and the resolution
//! of the user's login shell.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::env::{EnvSpec, build_env};
use crate::{PtySize, sys};

/// The program a PTY runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Program {
    /// The user's shell: `$SHELL`, else the shell in the passwd entry, else
    /// `/bin/sh` (see [`default_shell`]).
    #[default]
    DefaultShell,
    /// A specific shell. Treated like the default shell (started as a login
    /// shell if [`SpawnOptions::login_shell`] is set).
    Shell(PathBuf),
    /// A program run verbatim, never as a login shell. A `program` without
    /// a `/` is looked up in the child's `PATH`.
    Command {
        /// The executable.
        program: OsString,
        /// Arguments after `argv[0]`.
        args: Vec<OsString>,
    },
}

/// How to spawn a PTY. `Default` gives the user's login shell in `$HOME`
/// with `TERM=xterm-256color` at 80×24.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnOptions {
    /// What to run.
    pub program: Program,
    /// Start [`Program::DefaultShell`] / [`Program::Shell`] as a login shell
    /// (default `true`), see [`SpawnOptions::command_line`].
    pub login_shell: bool,
    /// Arguments for [`Program::DefaultShell`] / [`Program::Shell`], login
    /// shell or not (shell integration starts bash with `--posix`).
    /// Ignored for [`Program::Command`].
    pub shell_args: Vec<OsString>,
    /// Working directory. `None`, or a path that is not a directory (a
    /// deleted directory from a stale OSC 7 report), means `$HOME`.
    pub cwd: Option<PathBuf>,
    /// `TERM` for the child.
    pub term: String,
    /// `TERM_PROGRAM_VERSION` for the child (defaults to this crate's
    /// version, which is the workspace version).
    pub term_program_version: String,
    /// Extra environment variables, applied last (they override anything,
    /// including `TERM`).
    pub env: Vec<(OsString, OsString)>,
    /// Variables to remove from the environment (applied before `env`, after
    /// meltty's defaults, so `COLORTERM` can be removed too).
    pub env_remove: Vec<OsString>,
    /// Directories appended to `PATH` after everything else (`env`
    /// included), unless already in it: programs that come with meltty,
    /// found after the user's own. Without a `PATH`,
    /// [`DEFAULT_PATH`](crate::DEFAULT_PATH) is searched first.
    pub path_append: Vec<PathBuf>,
    /// Initial size.
    pub size: PtySize,
}

impl Default for SpawnOptions {
    fn default() -> Self {
        Self {
            program: Program::DefaultShell,
            login_shell: true,
            shell_args: Vec::new(),
            cwd: None,
            term: "xterm-256color".to_owned(),
            term_program_version: env!("CARGO_PKG_VERSION").to_owned(),
            env: Vec::new(),
            env_remove: Vec::new(),
            path_append: Vec::new(),
            size: PtySize::default(),
        }
    }
}

/// A resolved command line: what is actually executed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLine {
    /// The executable (looked up in `PATH` if it contains no `/`).
    pub program: OsString,
    /// Arguments after `argv[0]`.
    pub args: Vec<OsString>,
    /// `argv[0]` when it differs from `program` (a login shell's `-zsh`).
    pub arg0: Option<OsString>,
}

impl fmt::Display for CommandLine {
    /// Space separated, for logs (no quoting).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", Path::new(&self.program).display())?;
        if let Some(arg0) = &self.arg0 {
            write!(f, " (argv[0] {})", arg0.display())?;
        }
        for arg in &self.args {
            write!(f, " {}", arg.display())?;
        }
        Ok(())
    }
}

impl SpawnOptions {
    /// The command line that will be executed.
    ///
    /// Shells are started as login shells by default, like Terminal.app,
    /// iTerm2 and Alacritty do on macOS (where the window server session
    /// does not run the login profile, so `/etc/zprofile`'s `path_helper`
    /// and `~/.zprofile` would otherwise never run):
    ///
    /// - **macOS**: `/usr/bin/login -flpq <user> /bin/zsh -fc 'exec -a "$1"
    ///   "$2"' meltty -<shell> <shell>`. `login` registers the session
    ///   (utmpx, so `who`/`last` see it) as Terminal.app and iTerm2 do;
    ///   `-f` skips authentication for the current user, `-l` keeps our
    ///   working directory and argv\[0\], `-p` keeps our environment, `-q`
    ///   suppresses the "Last login" banner. The intermediate `zsh -f` (no
    ///   rc files) only exists to set argv\[0\] to `-<shell>`, which marks
    ///   the shell as a login shell. This is exactly Alacritty's approach.
    ///   Falls back to the Linux behaviour if `/usr/bin/login` or `/bin/zsh`
    ///   is missing.
    /// - **Linux**: the shell itself with argv\[0\] `-<shell>`.
    ///
    /// [`SpawnOptions::shell_args`] follow the shell in both cases.
    /// [`Program::Command`] is executed as given.
    pub fn command_line(&self) -> CommandLine {
        let shell = match &self.program {
            Program::Command { program, args } => {
                return CommandLine {
                    program: program.clone(),
                    args: args.clone(),
                    arg0: None,
                };
            }
            Program::DefaultShell => default_shell(),
            Program::Shell(shell) => shell.clone(),
        };
        if !self.login_shell {
            return CommandLine {
                program: shell.into_os_string(),
                args: self.shell_args.clone(),
                arg0: None,
            };
        }
        if let Some(command) = sys::login_shell_command(&shell, &self.shell_args) {
            return command;
        }
        CommandLine {
            arg0: Some(login_arg0(&shell)),
            program: shell.into_os_string(),
            args: self.shell_args.clone(),
        }
    }

    /// The directory the child starts in: [`SpawnOptions::cwd`] if it is a
    /// directory, else the user's home directory, else `/`.
    pub fn working_directory(&self) -> PathBuf {
        if let Some(cwd) = &self.cwd {
            if cwd.is_dir() {
                return cwd.clone();
            }
            log::warn!(
                "working directory {} does not exist, using the home directory",
                cwd.display()
            );
        }
        home_dir()
    }

    /// The complete environment the child starts with, see
    /// [`SCRUBBED_VARS`](crate::SCRUBBED_VARS) for what is removed and
    /// [`SpawnOptions::path_append`] for what is added to `PATH`. On
    /// macOS, when no locale variable is inherited, `LANG` is set from the
    /// system's language and region (or `LC_CTYPE=UTF-8`), as Terminal.app
    /// does.
    pub fn environment(&self) -> Vec<(OsString, OsString)> {
        let cwd = self.working_directory();
        self.environment_from(std::env::vars_os(), &cwd)
    }

    /// [`SpawnOptions::environment`] for a given inherited environment and
    /// working directory.
    pub(crate) fn environment_from(
        &self,
        inherited: impl IntoIterator<Item = (OsString, OsString)>,
        cwd: &Path,
    ) -> Vec<(OsString, OsString)> {
        let locale = sys::locale_fallback();
        build_env(
            inherited,
            &EnvSpec {
                term: &self.term,
                term_program_version: &self.term_program_version,
                cwd: Some(cwd),
                extra: &self.env,
                remove: &self.env_remove,
                locale_fallback: locale
                    .as_ref()
                    .map(|(name, value)| (*name, value.as_os_str())),
                path_append: &self.path_append,
            },
        )
    }
}

/// `-<file name of shell>`, the argv\[0\] convention for login shells.
fn login_arg0(shell: &Path) -> OsString {
    let mut arg0 = OsString::from("-");
    arg0.push(shell.file_name().unwrap_or(OsStr::new("sh")));
    arg0
}

/// The user's shell: `$SHELL` if it names an executable, else the shell
/// from the passwd entry, else `/bin/sh`.
pub fn default_shell() -> PathBuf {
    let from_env = std::env::var_os("SHELL").map(PathBuf::from);
    let from_passwd = || sys::current_user().map(|user| user.shell);
    from_env
        .filter(|shell| sys::is_executable(shell))
        .or_else(|| from_passwd().filter(|shell| sys::is_executable(shell)))
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

/// The user's home directory: `$HOME` if it is a directory, else the one
/// from the passwd entry, else `/`.
pub(crate) fn home_dir() -> PathBuf {
    let from_env = std::env::var_os("HOME").map(PathBuf::from);
    let from_passwd = || sys::current_user().map(|user| user.home);
    from_env
        .filter(|home| home.is_absolute() && home.is_dir())
        .or_else(|| from_passwd().filter(|home| home.is_dir()))
        .unwrap_or_else(|| PathBuf::from("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shell_is_executable() {
        let shell = default_shell();
        assert!(shell.is_absolute(), "{}", shell.display());
        assert!(sys::is_executable(&shell));
    }

    #[test]
    fn command_runs_verbatim() {
        let options = SpawnOptions {
            program: Program::Command {
                program: "htop".into(),
                args: vec!["-d".into(), "10".into()],
            },
            ..SpawnOptions::default()
        };
        let cmd = options.command_line();
        assert_eq!(cmd.program, "htop");
        assert_eq!(cmd.args, ["-d", "10"]);
        assert_eq!(cmd.arg0, None);
    }

    #[test]
    fn shell_arguments_follow_the_shell() {
        let options = SpawnOptions {
            program: Program::Shell("/bin/bash".into()),
            login_shell: false,
            shell_args: vec!["--posix".into()],
            ..SpawnOptions::default()
        };
        assert_eq!(options.command_line().args, ["--posix"]);
        let command = SpawnOptions {
            program: Program::Command {
                program: "ls".into(),
                args: Vec::new(),
            },
            ..options
        };
        assert!(command.command_line().args.is_empty(), "not for commands");
    }

    #[test]
    fn non_login_shell_runs_plainly() {
        let options = SpawnOptions {
            program: Program::Shell("/bin/sh".into()),
            login_shell: false,
            ..SpawnOptions::default()
        };
        let cmd = options.command_line();
        assert_eq!(cmd.program, "/bin/sh");
        assert!(cmd.args.is_empty());
        assert_eq!(cmd.arg0, None);
    }

    #[test]
    fn login_arg0_prefixes_dash() {
        assert_eq!(login_arg0(Path::new("/usr/local/bin/fish")), "-fish");
        assert_eq!(login_arg0(Path::new("/")), "-sh");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_login_shell_goes_through_login() {
        let options = SpawnOptions {
            program: Program::Shell("/opt/homebrew/bin/fish".into()),
            ..SpawnOptions::default()
        };
        let cmd = options.command_line();
        assert_eq!(cmd.program, "/usr/bin/login");
        let user = sys::current_user().unwrap().name;
        assert_eq!(
            cmd.args,
            [
                OsStr::new("-flpq"),
                &user,
                OsStr::new("/bin/zsh"),
                OsStr::new("-fc"),
                OsStr::new(r#"exec -a "$1" "$2" "${@:3}""#),
                OsStr::new("meltty"),
                OsStr::new("-fish"),
                OsStr::new("/opt/homebrew/bin/fish"),
            ]
        );
        assert_eq!(cmd.arg0, None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_login_shell_gets_its_arguments() {
        let options = SpawnOptions {
            program: Program::Shell("/bin/sh".into()),
            shell_args: vec!["-c".into(), "echo \"$0\" $1".into(), "a b".into()],
            ..SpawnOptions::default()
        };
        let cmd = options.command_line();
        assert_eq!(cmd.args[cmd.args.len() - 3..], options.shell_args);
        // `login` itself needs no terminal: run what it would run.
        let zsh = cmd.args.iter().position(|a| a == "/bin/zsh").unwrap();
        let out = std::process::Command::new(&cmd.args[zsh])
            .args(&cmd.args[zsh + 1..])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "a b\n");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_login_shell_uses_dash_arg0() {
        let options = SpawnOptions {
            program: Program::Shell("/usr/bin/fish".into()),
            ..SpawnOptions::default()
        };
        let cmd = options.command_line();
        assert_eq!(cmd.program, "/usr/bin/fish");
        assert_eq!(cmd.arg0.as_deref(), Some(OsStr::new("-fish")));
    }

    #[test]
    fn working_directory_falls_back_to_home() {
        let options = SpawnOptions {
            cwd: Some("/definitely/not/a/real/dir".into()),
            ..SpawnOptions::default()
        };
        assert_eq!(options.working_directory(), home_dir());
        let tmp = std::env::temp_dir();
        let options = SpawnOptions {
            cwd: Some(tmp.clone()),
            ..SpawnOptions::default()
        };
        assert_eq!(options.working_directory(), tmp);
    }

    #[test]
    fn environment_sets_pwd_to_working_directory() {
        let options = SpawnOptions {
            term: "xterm-meltty".into(),
            ..SpawnOptions::default()
        };
        let env = options.environment_from(
            [
                ("PWD".into(), "/parent".into()),
                ("SHLVL".into(), "2".into()),
            ],
            Path::new("/some/dir"),
        );
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        assert_eq!(get("PWD"), Some("/some/dir".into()));
        assert_eq!(get("TERM"), Some("xterm-meltty".into()));
        assert_eq!(get("SHLVL"), None);
        assert_eq!(
            get("TERM_PROGRAM_VERSION"),
            Some(env!("CARGO_PKG_VERSION").into())
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_environment_gets_a_locale_when_none_is_inherited() {
        let options = SpawnOptions::default();
        let has = |env: &[(OsString, OsString)], name: &str| env.iter().any(|(k, _)| k == name);
        let env = options.environment_from([("PATH".into(), "/bin".into())], Path::new("/"));
        assert!(has(&env, "LANG") || has(&env, "LC_CTYPE"), "{env:?}");
        let env = options.environment_from([("LC_ALL".into(), "C".into())], Path::new("/"));
        assert!(!has(&env, "LANG") && !has(&env, "LC_CTYPE"), "{env:?}");
    }

    #[test]
    fn command_line_display() {
        let cmd = CommandLine {
            program: "/bin/zsh".into(),
            args: vec!["-c".into(), "true".into()],
            arg0: Some("-zsh".into()),
        };
        assert_eq!(cmd.to_string(), "/bin/zsh (argv[0] -zsh) -c true");
    }
}
