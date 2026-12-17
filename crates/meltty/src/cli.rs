//! Command line arguments.
//!
//! Hand-rolled: the interface is small, `-e` swallows everything after it
//! (like xterm and kitty), and arguments may not be valid UTF-8 (paths and
//! commands are passed through as `OsString`).

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use meltty_config::options::Page;

use crate::actions::{self, Command};
use crate::layout::LayoutCommand;
use crate::script::{self, Step};

/// Usage text for `--help` and argument errors.
pub const USAGE: &str = "\
usage: meltty [OPTIONS] [-e COMMAND [ARGS...]]
       meltty icat [OPTIONS] IMAGE...     Show images in the terminal
       meltty imgcat [OPTIONS] IMAGE...   The same, with iTerm2 imgcat's
                                          options

In meltty's shells `icat` and `imgcat` run these too (`icat --help`).

Options:
  -e, --command COMMAND [ARGS...]  Run COMMAND instead of the shell (takes
                                   all remaining arguments)
  -d, --working-directory DIR      Start in DIR (default: the current
                                   directory)
      --config PATH                Read the configuration from PATH
  -l, --layout NAME                Open the windows of the layout NAME
                                   ([layouts.NAME] in the configuration)
                                   instead of restoring the last session;
                                   -d is where its panes without a cwd
                                   start
      --no-restore                 Open a new window instead of the windows
                                   open when meltty last quit
      --print-default-config       Print the default configuration and exit
      --check-config               Print every problem in the configuration
                                   file (see --config) and exit; fails when
                                   there are any
  -V, --version                    Print the version and exit
  -h, --help                       Print this help and exit

Headless rendering (no window):
      --snapshot OUT.png           Render a terminal to a PNG and exit
      --size COLSxROWS             Terminal size (default 100x30)
      --input FILE                 Feed FILE's bytes to the terminal
                                   (instead of -e)
      --wait-ms N                  Wait at most N ms for the command to exit
                                   (default 5000)
      --scale F                    Display scale factor (default 2)
      --snapshot-layout ACTIONS    Split the --size area first: pane and
                                   tab actions separated by commas, e.g.
                                   split_right,split_down,focus_pane_left;
                                   every pane gets the --input bytes or
                                   runs -e
      --layout NAME                Render the active tab of the first
                                   window of a named layout: panes with a
                                   command run it, the others get the
                                   --input bytes or run -e
      --timestamps                 Show when each line was written
                                   (toggle_timestamps)
      --settings-snapshot OUT.png  Render the settings window to a PNG and
                                   exit; changes made by --steps are
                                   written to the --config file
      --settings-page NAME         The page shown (default appearance)
      --steps STEPS                Input played first, as in
                                   MELTTY_DEBUG_ACTIONS: move=XxY (physical
                                   pixels), press=left, release=left,
                                   wheel=N, key=COMBO, type=TEXT, sleep=MS,
                                   appearance=light|dark (the system's,
                                   dark at first)
  (with --settings-snapshot, --size is WIDTHxHEIGHT in logical pixels,
   default 980x680)
";

/// Parsed command line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cli {
    /// `-e COMMAND ARGS…`: the program and its arguments.
    pub command: Option<Vec<OsString>>,
    /// `--working-directory DIR`.
    pub working_directory: Option<PathBuf>,
    /// `--config PATH`.
    pub config: Option<PathBuf>,
    /// `--no-restore`: do not restore the session.
    pub no_restore: bool,
    /// `--layout NAME`: open the windows of a named layout.
    pub layout: Option<String>,
    /// `--print-default-config`.
    pub print_default_config: bool,
    /// `--check-config`.
    pub check_config: bool,
    /// `--version`.
    pub version: bool,
    /// `--help`.
    pub help: bool,
    /// `--snapshot OUT.png` and its options.
    pub snapshot: Option<SnapshotArgs>,
    /// `--settings-snapshot OUT.png` and its options.
    pub settings_snapshot: Option<SettingsSnapshotArgs>,
}

/// Options of the headless `--snapshot` mode.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotArgs {
    /// Where to write the PNG.
    pub out: PathBuf,
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
    /// A file whose bytes are fed to the terminal.
    pub input: Option<PathBuf>,
    /// How long to wait for `-e COMMAND` to exit.
    pub wait: Duration,
    /// Display scale factor (physical pixels per logical pixel).
    pub scale: f32,
    /// `--snapshot-layout`: pane and tab commands applied before
    /// rendering.
    pub layout: Vec<LayoutCommand>,
    /// `--timestamps`: show when each line was written.
    pub timestamps: bool,
}

impl SnapshotArgs {
    /// Defaults for a snapshot written to `out`.
    pub fn new(out: PathBuf) -> SnapshotArgs {
        SnapshotArgs {
            out,
            cols: 100,
            rows: 30,
            input: None,
            wait: Duration::from_millis(5000),
            scale: 2.0,
            layout: Vec::new(),
            timestamps: false,
        }
    }
}

/// Options of the headless `--settings-snapshot` mode.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsSnapshotArgs {
    /// Where to write the PNG.
    pub out: PathBuf,
    /// Width of the window, logical pixels.
    pub width: u32,
    /// Height of the window, logical pixels.
    pub height: u32,
    /// Display scale factor (physical pixels per logical pixel).
    pub scale: f32,
    /// The page shown first.
    pub page: Page,
    /// `--steps`: input played before the frame is drawn.
    pub steps: Vec<Step>,
}

impl SettingsSnapshotArgs {
    /// Defaults for a snapshot written to `out`.
    pub fn new(out: PathBuf) -> SettingsSnapshotArgs {
        SettingsSnapshotArgs {
            out,
            width: 980,
            height: 680,
            scale: 2.0,
            page: Page::Appearance,
            steps: Vec::new(),
        }
    }
}

/// A command line error, shown with the usage text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError(pub String);

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CliError {}

/// Largest terminal size accepted by `--size`.
const MAX_SNAPSHOT_CELLS: u16 = 1000;

/// Parse the arguments after the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Cli, CliError> {
    let mut cli = Cli::default();
    let mut snapshot_out = None;
    let mut size = None;
    let mut input = None;
    let mut wait = None;
    let mut scale = None;
    let mut layout = None;
    let mut settings_out = None;
    let mut settings_page = None;
    let mut steps = None;
    let mut timestamps = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        // `--name=value` form.
        let (name, inline) = match text.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_owned(), Some(OsString::from(v))),
            _ => (text.into_owned(), None),
        };
        let mut value = |what: &str| -> Result<OsString, CliError> {
            match inline.clone() {
                Some(v) => Ok(v),
                None => args
                    .next()
                    .ok_or_else(|| CliError(format!("{what} needs a value"))),
            }
        };
        match name.as_str() {
            "-e" | "--command" => {
                let mut command: Vec<OsString> = inline.into_iter().collect();
                command.extend(args.by_ref());
                if command.is_empty() {
                    return Err(CliError(format!("{name} needs a command")));
                }
                cli.command = Some(command);
            }
            "-d" | "--working-directory" => {
                cli.working_directory = Some(PathBuf::from(value(&name)?));
            }
            "--config" => cli.config = Some(PathBuf::from(value(&name)?)),
            "-l" | "--layout" => {
                let v = value(&name)?;
                let layout = v
                    .into_string()
                    .map_err(|v| CliError(format!("{name}: invalid text {v:?}")))?;
                cli.layout = Some(layout);
            }
            "--print-default-config" => cli.print_default_config = true,
            "--check-config" => cli.check_config = true,
            "--no-restore" => cli.no_restore = true,
            "-V" | "--version" => cli.version = true,
            "-h" | "--help" => cli.help = true,
            "--snapshot" => snapshot_out = Some(PathBuf::from(value(&name)?)),
            "--size" => size = Some(value(&name)?),
            "--input" => input = Some(PathBuf::from(value(&name)?)),
            "--wait-ms" => {
                let ms: u64 = parse_number(&name, &value(&name)?)?;
                wait = Some(Duration::from_millis(ms));
            }
            "--scale" => {
                let s: f32 = parse_number(&name, &value(&name)?)?;
                if !(s.is_finite() && (0.25..=8.0).contains(&s)) {
                    return Err(CliError(format!(
                        "--scale must be between 0.25 and 8, not {s}"
                    )));
                }
                scale = Some(s);
            }
            "--snapshot-layout" => layout = Some(parse_layout(&value(&name)?)?),
            "--settings-snapshot" => settings_out = Some(PathBuf::from(value(&name)?)),
            "--settings-page" => {
                let v = value(&name)?;
                let page = v.to_str().and_then(Page::from_name).ok_or_else(|| {
                    let pages: Vec<&str> = Page::ALL.iter().map(|p| p.slug()).collect();
                    CliError(format!(
                        "--settings-page: unknown page {v:?} (one of {})",
                        pages.join(", ")
                    ))
                })?;
                settings_page = Some(page);
            }
            "--steps" => {
                let v = value(&name)?;
                let text = v
                    .to_str()
                    .ok_or_else(|| CliError(format!("--steps: invalid text {v:?}")))?;
                steps = Some(script::parse(text).map_err(|e| CliError(format!("--steps: {e}")))?);
            }
            "--timestamps" => timestamps = true,
            _ => return Err(CliError(format!("unexpected argument {name:?}"))),
        }
    }

    if snapshot_out.is_some() && settings_out.is_some() {
        return Err(CliError(
            "--snapshot and --settings-snapshot cannot be used together".into(),
        ));
    }
    if cli.layout.is_some() && layout.is_some() {
        return Err(CliError(
            "--layout and --snapshot-layout cannot be used together".into(),
        ));
    }
    if cli.layout.is_some() && cli.command.is_some() && snapshot_out.is_none() {
        return Err(CliError(
            "--layout and -e cannot be used together (a layout says what its panes run)".into(),
        ));
    }
    let settings_only = [
        ("--settings-page", settings_page.is_some()),
        ("--steps", steps.is_some()),
    ];
    if settings_out.is_none()
        && let Some((option, _)) = settings_only.iter().find(|(_, given)| *given)
    {
        return Err(CliError(format!("{option} needs --settings-snapshot")));
    }
    if let Some(out) = settings_out {
        let terminal_only = [
            ("--input", input.is_some()),
            ("--wait-ms", wait.is_some()),
            ("--snapshot-layout", layout.is_some()),
            ("--layout", cli.layout.is_some()),
            ("--timestamps", timestamps),
            ("-e", cli.command.is_some()),
        ];
        if let Some((option, _)) = terminal_only.iter().find(|(_, given)| *given) {
            return Err(CliError(format!(
                "{option} cannot be used with --settings-snapshot"
            )));
        }
        let mut snap = SettingsSnapshotArgs::new(out);
        if let Some(size) = size {
            (snap.width, snap.height) = parse_window_size(&size)?;
        }
        if let Some(scale) = scale {
            snap.scale = scale;
        }
        snap.page = settings_page.unwrap_or(Page::Appearance);
        snap.steps = steps.unwrap_or_default();
        cli.settings_snapshot = Some(snap);
        return Ok(cli);
    }

    let snapshot_only = [
        ("--size", size.is_some()),
        ("--input", input.is_some()),
        ("--wait-ms", wait.is_some()),
        ("--scale", scale.is_some()),
        ("--snapshot-layout", layout.is_some()),
        ("--timestamps", timestamps),
    ];
    match snapshot_out {
        Some(out) => {
            let mut snap = SnapshotArgs::new(out);
            if let Some(size) = size {
                (snap.cols, snap.rows) = parse_size(&size)?;
            }
            if input.is_some() && cli.command.is_some() {
                return Err(CliError("--input and -e cannot be used together".into()));
            }
            snap.input = input;
            if let Some(wait) = wait {
                snap.wait = wait;
            }
            if let Some(scale) = scale {
                snap.scale = scale;
            }
            snap.layout = layout.unwrap_or_default();
            snap.timestamps = timestamps;
            cli.snapshot = Some(snap);
        }
        None => {
            if let Some((option, _)) = snapshot_only.iter().find(|(_, given)| *given) {
                return Err(CliError(format!("{option} needs --snapshot")));
            }
        }
    }
    Ok(cli)
}

/// `--snapshot-layout`: action names as in `MELTTY_DEBUG_ACTIONS`, only
/// pane and tab actions.
fn parse_layout(value: &OsStr) -> Result<Vec<LayoutCommand>, CliError> {
    let text = value
        .to_str()
        .ok_or_else(|| CliError(format!("--snapshot-layout: invalid text {value:?}")))?;
    let steps = script::parse(text).map_err(|e| CliError(format!("--snapshot-layout: {e}")))?;
    steps
        .into_iter()
        .map(|step| match step {
            Step::Action(action) => match actions::command(&action) {
                Command::Layout(command) => Ok(command),
                _ => Err(CliError(format!(
                    "--snapshot-layout: {action} is not a pane or tab action"
                ))),
            },
            other => Err(CliError(format!(
                "--snapshot-layout: {other:?} is not an action"
            ))),
        })
        .collect()
}

fn parse_number<T: std::str::FromStr>(name: &str, value: &OsStr) -> Result<T, CliError> {
    value
        .to_str()
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| CliError(format!("{name}: invalid number {value:?}")))
}

/// `COLSxROWS`, e.g. `100x30`.
fn parse_size(value: &OsStr) -> Result<(u16, u16), CliError> {
    let err = || CliError(format!("--size: expected COLSxROWS, got {value:?}"));
    let s = value.to_str().ok_or_else(err)?;
    let (cols, rows) = s.split_once(['x', 'X']).ok_or_else(err)?;
    let cols: u16 = cols.trim().parse().map_err(|_| err())?;
    let rows: u16 = rows.trim().parse().map_err(|_| err())?;
    if !(2..=MAX_SNAPSHOT_CELLS).contains(&cols) || !(1..=MAX_SNAPSHOT_CELLS).contains(&rows) {
        return Err(CliError(format!(
            "--size: {cols}x{rows} is out of range (2x1 to {MAX_SNAPSHOT_CELLS}x{MAX_SNAPSHOT_CELLS})"
        )));
    }
    Ok((cols, rows))
}

/// The settings window's `WIDTHxHEIGHT`, logical pixels.
fn parse_window_size(value: &OsStr) -> Result<(u32, u32), CliError> {
    let err = || CliError(format!("--size: expected WIDTHxHEIGHT, got {value:?}"));
    let s = value.to_str().ok_or_else(err)?;
    let (w, h) = s.split_once(['x', 'X']).ok_or_else(err)?;
    let w: u32 = w.trim().parse().map_err(|_| err())?;
    let h: u32 = h.trim().parse().map_err(|_| err())?;
    if !(320..=4000).contains(&w) || !(200..=4000).contains(&h) {
        return Err(CliError(format!(
            "--size: {w}x{h} is out of range (320x200 to 4000x4000)"
        )));
    }
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Cli, CliError> {
        parse(list.iter().map(OsString::from))
    }

    #[test]
    fn no_arguments() {
        assert_eq!(args(&[]).unwrap(), Cli::default());
    }

    #[test]
    fn command_takes_the_rest() {
        let cli = args(&["-d", "/tmp", "-e", "vim", "-d", "x"]).unwrap();
        assert_eq!(cli.working_directory, Some(PathBuf::from("/tmp")));
        let command: Vec<OsString> = ["vim", "-d", "x"].map(OsString::from).into();
        assert_eq!(cli.command, Some(command));
        assert!(args(&["-e"]).is_err());
    }

    #[test]
    fn flags() {
        let cli = args(&["--version", "--check-config", "--config=/x.toml"]).unwrap();
        assert!(cli.version && cli.check_config);
        assert!(!cli.no_restore);
        assert!(args(&["--no-restore"]).unwrap().no_restore);
        assert_eq!(cli.config, Some(PathBuf::from("/x.toml")));
        assert!(args(&["-h"]).unwrap().help);
        assert!(args(&["--bogus"]).is_err());
        assert!(args(&["--config"]).is_err());
    }

    #[test]
    fn named_layouts() {
        let cli = args(&["--layout", "dev", "-d", "/src"]).unwrap();
        assert_eq!(cli.layout.as_deref(), Some("dev"));
        assert!(cli.snapshot.is_none());
        assert_eq!(
            args(&["-l", "my layout"]).unwrap().layout.as_deref(),
            Some("my layout")
        );
        assert_eq!(args(&["--layout=x"]).unwrap().layout.as_deref(), Some("x"));
        assert!(args(&["--layout"]).is_err());
        assert!(args(&["--layout", "dev", "-e", "ls"]).is_err());
        let cli = args(&["--snapshot", "o.png", "--layout", "dev", "-e", "ls"]).unwrap();
        assert_eq!(cli.layout.as_deref(), Some("dev"));
        assert!(cli.snapshot.is_some());
        let both = [
            "--snapshot",
            "o",
            "--layout",
            "dev",
            "--snapshot-layout",
            "split_right",
        ];
        assert!(args(&both).is_err());
        assert!(args(&["--settings-snapshot", "o", "--layout", "dev"]).is_err());
    }

    #[test]
    fn snapshot_options() {
        let cli = args(&[
            "--snapshot",
            "out.png",
            "--size",
            "80x24",
            "--wait-ms",
            "100",
            "--scale",
            "1",
            "-e",
            "ls",
        ])
        .unwrap();
        let snap = cli.snapshot.unwrap();
        assert_eq!(snap.out, PathBuf::from("out.png"));
        assert_eq!((snap.cols, snap.rows), (80, 24));
        assert_eq!(snap.wait, Duration::from_millis(100));
        assert_eq!(snap.scale, 1.0);
        assert_eq!(cli.command.map(|c| c.len()), Some(1));

        let snap = args(&["--snapshot", "o.png", "--input", "f"])
            .unwrap()
            .snapshot
            .unwrap();
        assert_eq!((snap.cols, snap.rows), (100, 30));
        assert_eq!(snap.input, Some(PathBuf::from("f")));
        assert!(snap.layout.is_empty());
        assert!(!snap.timestamps);
        let snap = args(&["--snapshot", "o.png", "--timestamps"]);
        assert!(snap.unwrap().snapshot.unwrap().timestamps);

        let snap = args(&[
            "--snapshot",
            "o.png",
            "--snapshot-layout=split_right, goto_tab=2,toggle_zoom",
        ])
        .unwrap()
        .snapshot
        .unwrap();
        use meltty_mux::Direction;
        assert_eq!(
            snap.layout,
            [
                LayoutCommand::Split(Direction::Right),
                LayoutCommand::GotoTab(2),
                LayoutCommand::ToggleZoom,
            ]
        );
    }

    #[test]
    fn settings_snapshot_options() {
        let cli = args(&[
            "--settings-snapshot",
            "s.png",
            "--size",
            "800x600",
            "--scale=1",
            "--settings-page",
            "keybindings",
            "--steps",
            "move=10x20,press=left,release=left,key=tab,type=abc",
        ])
        .unwrap();
        let snap = cli.settings_snapshot.unwrap();
        assert_eq!(snap.out, PathBuf::from("s.png"));
        assert_eq!((snap.width, snap.height, snap.scale), (800, 600, 1.0));
        assert_eq!(snap.page, Page::Keybindings);
        assert_eq!(snap.steps.len(), 5);
        assert!(cli.snapshot.is_none());
        let snap = args(&[
            "--settings-snapshot",
            "s.png",
            "--settings-page=Notifications & Bell",
        ])
        .unwrap()
        .settings_snapshot
        .unwrap();
        assert_eq!(snap.page, Page::Notifications);
        assert_eq!((snap.width, snap.height), (980, 680));
    }

    #[test]
    fn settings_snapshot_errors() {
        assert!(
            args(&["--settings-page", "colors"]).is_err(),
            "needs --settings-snapshot"
        );
        assert!(args(&["--steps", "key=tab"]).is_err());
        assert!(args(&["--settings-snapshot", "o", "--settings-page", "nowhere"]).is_err());
        assert!(args(&["--settings-snapshot", "o", "--steps", "press=thumb"]).is_err());
        assert!(args(&["--settings-snapshot", "o", "--size", "10x10"]).is_err());
        assert!(args(&["--settings-snapshot", "o", "--input", "f"]).is_err());
        assert!(args(&["--settings-snapshot", "o", "--snapshot", "p"]).is_err());
        assert!(args(&["--settings-snapshot", "o", "-e", "ls"]).is_err());
        assert!(args(&["--settings-snapshot", "o", "--timestamps"]).is_err());
    }

    #[test]
    fn snapshot_errors() {
        assert!(args(&["--size", "80x24"]).is_err(), "needs --snapshot");
        assert!(args(&["--snapshot", "o", "--size", "80"]).is_err());
        assert!(args(&["--snapshot", "o", "--size", "0x10"]).is_err());
        assert!(args(&["--snapshot", "o", "--size", "5000x10"]).is_err());
        assert!(args(&["--snapshot", "o", "--scale", "nan"]).is_err());
        assert!(args(&["--snapshot", "o", "--input", "f", "-e", "ls"]).is_err());
        assert!(
            args(&["--snapshot-layout", "split_right"]).is_err(),
            "needs --snapshot"
        );
        assert!(args(&["--snapshot", "o", "--snapshot-layout", "copy"]).is_err());
        assert!(args(&["--snapshot", "o", "--snapshot-layout", "split_sideways"]).is_err());
        assert!(args(&["--snapshot", "o", "--snapshot-layout", "sleep=5"]).is_err());
        assert!(args(&["--timestamps"]).is_err(), "needs --snapshot");
    }
}
