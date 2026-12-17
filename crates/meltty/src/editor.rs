//! The editor that opens a file at a line: for a click on `path:line`
//! and the context menu's Open in Editor.
//!
//! [`Editor::detect`] picks it: `links.editor`, else `$VISUAL`, then
//! `$EDITOR` (from `terminal.env`, meltty's own environment, then the
//! user's login shell, which [`warm_up`] asks in the background because
//! an app started from the Dock or Finder has neither), else the first
//! of VS Code, Zed, Sublime Text and vim found, also in the usual
//! install places: the Dock's `PATH` is short.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Editors that take `+LINE FILE`.
const PLUS_LINE: [&str; 9] = [
    "vi", "vim", "nvim", "gvim", "mvim", "nano", "emacs", "micro", "kak",
];

/// Editors that take `FILE:LINE[:COLUMN]` (VS Code after `-g`).
const COLON_LINE: [&str; 7] = [
    "hx",
    "helix",
    "zed",
    "code",
    "code-insiders",
    "codium",
    "subl",
];

/// Editors with a window of their own, run in the background; the rest
/// run in a split of meltty.
const WINDOWED: [&str; 8] = [
    "code",
    "code-insiders",
    "codium",
    "cursor",
    "zed",
    "subl",
    "mate",
    "gvim",
];

/// Where to look besides `PATH`.
const EXTRA_DIRS: [&str; 4] = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];

/// Editors tried when none is set, with the places their command line
/// tool hides on macOS.
const PRESETS: [(&str, &str); 3] = [
    (
        "code",
        "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
    ),
    ("zed", "/Applications/Zed.app/Contents/MacOS/cli"),
    (
        "subl",
        "/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl",
    ),
];

/// The terminal editors tried last.
const TERMINAL_PRESETS: [&str; 3] = ["nvim", "vim", "vi"];

/// An editor: a program and its arguments, perhaps with placeholders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    argv: Vec<String>,
}

/// A file opened in an editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// The command line.
    pub argv: Vec<OsString>,
    /// Whether the editor has a window of its own: run it in the
    /// background, else in a split.
    pub windowed: bool,
}

impl Editor {
    /// The editor given as a command line (`$EDITOR`'s form: a program
    /// and its arguments split at blanks), if it is not empty.
    pub fn from_command_line(line: &str) -> Option<Editor> {
        let argv: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        (!argv.is_empty()).then_some(Editor { argv })
    }

    /// The editor `config` asks for or the machine has.
    pub fn of(config: &meltty_config::Config) -> Option<Editor> {
        Editor::detect(&config.links.editor, &config.terminal.env)
    }

    /// The editor to use: `links` (`links.editor`), else `$VISUAL`, then
    /// `$EDITOR` (`env` is `terminal.env`), else one found on the
    /// machine. `None` when there is none.
    pub fn detect(links: &[String], env: &BTreeMap<String, String>) -> Option<Editor> {
        let editor = if links.is_empty() {
            ["VISUAL", "EDITOR"]
                .into_iter()
                .find_map(|name| variable(name, env))
                .and_then(|line| Editor::from_command_line(&line))
                .or_else(preset)?
        } else {
            Editor {
                argv: links.to_vec(),
            }
        };
        Some(editor.resolved())
    }

    /// The editor with its program given by its full path, where it is
    /// found.
    fn resolved(mut self) -> Editor {
        if let Some(program) = self.argv.first_mut()
            && !program.contains('/')
            && let Some(found) = find_program(program)
        {
            *program = found.to_string_lossy().into_owned();
        }
        self
    }

    /// The name of the program, without its directory.
    fn program(&self) -> String {
        self.argv
            .first()
            .and_then(|p| Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Opening `path` at `line` and `column`.
    pub fn open(&self, path: &Path, line: Option<u32>, column: Option<u32>) -> Edit {
        Edit {
            argv: self.command(path, line, column),
            windowed: WINDOWED.contains(&self.program().as_str()),
        }
    }

    /// The command line that opens `path` at `line` (and `column`).
    /// `{file}`, `{line}` and `{column}` in an argument are filled in
    /// (a missing number is 1); with no `{file}` the line goes the way
    /// the editor takes it: `+LINE FILE` for vi, vim, nvim, nano, emacs,
    /// micro and kak, `FILE:LINE[:COLUMN]` for hx, zed, code and subl
    /// (VS Code after `-g`), just the file for others.
    pub fn command(&self, path: &Path, line: Option<u32>, column: Option<u32>) -> Vec<OsString> {
        if self.argv.iter().any(|a| a.contains("{file}")) {
            let line = line.unwrap_or(1).to_string();
            let column = column.unwrap_or(1).to_string();
            return self
                .argv
                .iter()
                .map(|arg| fill(arg, path, &line, &column))
                .collect();
        }
        let mut argv: Vec<OsString> = self.argv.iter().map(OsString::from).collect();
        let program = self.program();
        match line {
            Some(line) if PLUS_LINE.contains(&program.as_str()) => {
                argv.push(format!("+{line}").into());
                argv.push(path.into());
            }
            Some(line) if COLON_LINE.contains(&program.as_str()) => {
                if program.starts_with("code") || program == "codium" {
                    argv.push("-g".into());
                }
                let mut arg = path.as_os_str().to_owned();
                arg.push(format!(":{line}"));
                if let Some(column) = column {
                    arg.push(format!(":{column}"));
                }
                argv.push(arg);
            }
            _ => argv.push(path.into()),
        }
        argv
    }
}

/// `arg` with its placeholders filled in; the file's name is kept as it is.
fn fill(arg: &str, path: &Path, line: &str, column: &str) -> OsString {
    let Some((before, after)) = arg.split_once("{file}") else {
        return arg
            .replace("{line}", line)
            .replace("{column}", column)
            .into();
    };
    let mut out = OsString::from(before.replace("{line}", line).replace("{column}", column));
    out.push(path);
    out.push(fill(after, path, line, column));
    out
}

/// The editor found on the machine: VS Code, Zed, Sublime Text, then vim.
fn preset() -> Option<Editor> {
    let windowed = PRESETS.iter().find_map(|(name, bundle)| {
        find_program(name).or_else(|| Some(PathBuf::from(bundle)).filter(|p| p.is_file()))
    });
    let found = windowed.or_else(|| TERMINAL_PRESETS.iter().find_map(|name| find_program(name)))?;
    Some(Editor {
        argv: vec![found.to_string_lossy().into_owned()],
    })
}

/// The first executable called `name` in `PATH` or the usual places.
fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin"));
    std::env::split_paths(&path)
        .chain(EXTRA_DIRS.iter().map(PathBuf::from))
        .chain(home)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The variable `name` for the editor: `terminal.env`, meltty's own
/// environment, the login shell's; a blank value counts as unset.
fn variable(name: &str, env: &BTreeMap<String, String>) -> Option<String> {
    let set = |v: &str| !v.trim().is_empty();
    env.get(name)
        .filter(|v| set(v))
        .cloned()
        .or_else(|| std::env::var(name).ok().filter(|v| set(v)))
        .or_else(|| login_variable(name))
}

/// What the user's login shell has in `$VISUAL` and `$EDITOR`, once
/// asked (see [`warm_up`]).
static LOGIN: OnceLock<BTreeMap<&'static str, String>> = OnceLock::new();

/// The longest the login shell gets to answer.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(3);

fn login_variable(name: &str) -> Option<String> {
    LOGIN.get()?.get(name).cloned()
}

/// Ask the user's login shell for `$VISUAL` and `$EDITOR` in the
/// background, unless meltty's environment has one: an app started from
/// the Dock or Finder does not get what the shell's startup files set.
pub fn warm_up() {
    // Scripted runs leave the user's login shell alone.
    if std::env::var_os("MELTTY_DEBUG_ACTIONS").is_some() {
        return;
    }
    if ["VISUAL", "EDITOR"]
        .into_iter()
        .any(|name| std::env::var(name).is_ok_and(|v| !v.trim().is_empty()))
    {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("login-env".into())
        .spawn(|| {
            let _ = LOGIN.set(ask_login_shell().unwrap_or_default());
        });
    if let Err(e) = spawned {
        log::debug!("cannot ask the login shell for the editor: {e}");
    }
}

/// `$VISUAL` and `$EDITOR` of an interactive login shell, within
/// [`LOGIN_TIMEOUT`].
fn ask_login_shell() -> Option<BTreeMap<&'static str, String>> {
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty())?;
    let mut child = Command::new(shell)
        .args([
            "-l",
            "-i",
            "-c",
            "printf '\\n%s\\n%s\\n' \"$VISUAL\" \"$EDITOR\"",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait().ok()? {
            Some(status) if status.success() => break,
            Some(_) => return None,
            None if start.elapsed() > LOGIN_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    // The shell's startup files may print too: the answer is the last
    // two lines.
    let mut lines = out.lines().rev();
    let editor = lines.next()?.trim().to_owned();
    let visual = lines.next()?.trim().to_owned();
    let mut found = BTreeMap::new();
    for (name, value) in [("VISUAL", visual), ("EDITOR", editor)] {
        if !value.is_empty() {
            found.insert(name, value);
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(argv: Vec<OsString>) -> Vec<String> {
        argv.into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn command(editor: &str, line: Option<u32>, column: Option<u32>) -> Vec<String> {
        let editor = Editor::from_command_line(editor).unwrap();
        words(editor.command(Path::new("/a b/f.rs"), line, column))
    }

    #[test]
    fn editors_get_the_line_their_way() {
        assert_eq!(command("vim", Some(3), None), ["vim", "+3", "/a b/f.rs"]);
        assert_eq!(
            command("/usr/bin/emacs -nw", Some(3), Some(4)),
            ["/usr/bin/emacs", "-nw", "+3", "/a b/f.rs"]
        );
        assert_eq!(command("hx", Some(3), Some(4)), ["hx", "/a b/f.rs:3:4"]);
        assert_eq!(
            command("code -w", Some(3), None),
            ["code", "-w", "-g", "/a b/f.rs:3"]
        );
        assert_eq!(command("subl", Some(3), None), ["subl", "/a b/f.rs:3"]);
        assert_eq!(command("ed", Some(3), None), ["ed", "/a b/f.rs"]);
        assert_eq!(command("nvim", None, None), ["nvim", "/a b/f.rs"]);
        assert_eq!(Editor::from_command_line("  "), None);
    }

    #[test]
    fn placeholders_are_filled_in() {
        let editor = Editor {
            argv: ["idea", "--line", "{line}", "--column={column}", "{file}"]
                .map(str::to_owned)
                .to_vec(),
        };
        let path = Path::new("/a b/f.rs");
        assert_eq!(
            words(editor.command(path, Some(7), Some(2))),
            ["idea", "--line", "7", "--column=2", "/a b/f.rs"]
        );
        assert_eq!(
            words(editor.command(path, None, None)),
            ["idea", "--line", "1", "--column=1", "/a b/f.rs"]
        );
        let joined = Editor {
            argv: ["code", "-g", "{file}:{line}:{column}"]
                .map(str::to_owned)
                .to_vec(),
        };
        assert_eq!(
            words(joined.command(path, Some(7), None)),
            ["code", "-g", "/a b/f.rs:7:1"]
        );
    }

    #[test]
    fn editors_with_windows_run_in_the_background() {
        let path = Path::new("/f.rs");
        let windowed = |line: &str| {
            Editor::from_command_line(line)
                .unwrap()
                .open(path, None, None)
        };
        assert!(windowed("/usr/local/bin/code").windowed);
        assert!(windowed("zed").windowed);
        assert!(!windowed("nvim").windowed);
    }

    #[test]
    fn links_editor_beats_the_environment() {
        let mut env = BTreeMap::new();
        env.insert("VISUAL".to_owned(), "nano".to_owned());
        let links = ["idea".to_owned(), "{file}".to_owned()];
        let editor = Editor::detect(&links, &env).unwrap();
        assert_eq!(editor.program(), "idea");
        // terminal.env is the next, ahead of what meltty runs in.
        let editor = Editor::detect(&[], &env).unwrap();
        assert_eq!(editor.program(), "nano");
    }
}
