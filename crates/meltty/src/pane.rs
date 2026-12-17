//! A pane: one terminal, the PTY running its program and the pane's UI
//! state.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use meltty_config::Config;
use meltty_input::MouseModes;
use meltty_pty::{ExitStatus, Program, Pty, PtySize, SpawnError, SpawnOptions};
use meltty_term::{PointerShape, TermEvent, TermSize, Terminal};
use parking_lot::{FairMutex, Mutex};

use crate::bin_dir;
use crate::config;
use crate::io::{self, IoShared, Notify, OutputHandler};
use crate::paint::cursor::Preedit;
use crate::paint::{self, PaneRender, decor};
use crate::platform;
use crate::scrollback::TempFile;
use crate::shell_integration;
use crate::tabs::PaneChrome;
use crate::triggers::{Highlights, Scanner};

/// Identifies a pane. Unique in the process (panes can move between
/// windows), allocated by [`PaneId::next`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PaneId(u64);

impl PaneId {
    /// A new, never used id.
    pub fn next() -> PaneId {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        PaneId(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Display for PaneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pane {}", self.0)
    }
}

/// What a new pane runs and where.
#[derive(Debug, Clone, Default)]
pub struct PaneLaunch {
    /// `-e COMMAND ARGS…`; `None` runs the configured or login shell.
    pub command: Option<Vec<OsString>>,
    /// Working directory; `None` is the configured one, else `$HOME`.
    pub cwd: Option<PathBuf>,
}

impl PaneLaunch {
    /// What the command line asks for: `-e COMMAND`, started in
    /// `--working-directory`, else in the directory meltty was started in
    /// (as a shell would) unless `terminal.working_directory` is set or
    /// that is the root directory, as when started from the desktop.
    pub fn from_cli(
        command: Option<Vec<OsString>>,
        working_directory: Option<PathBuf>,
        config: &Config,
    ) -> PaneLaunch {
        let cwd = working_directory.or_else(|| {
            if config.terminal.working_directory.is_some() {
                return None;
            }
            std::env::current_dir()
                .ok()
                .filter(|dir| dir.parent().is_some())
        });
        PaneLaunch { command, cwd }
    }
}

/// One terminal with its PTY.
pub struct Pane {
    id: PaneId,
    term: Arc<FairMutex<Terminal>>,
    pty: Pty,
    io: Arc<IoShared>,
    reader: Option<JoinHandle<()>>,
    size: TermSize,
    /// Title set by the program (OSC 0/2); `None` is the default title.
    pub title: Option<String>,
    /// Name of the program in the foreground when last looked up (see
    /// [`Pane::foreground_name`]), the title when the program set none.
    pub process_name: Option<String>,
    /// The program's mouse reporting modes, kept up to date from
    /// [`TermEvent::MouseModesChanged`].
    pub mouse_modes: MouseModes,
    /// The alternate screen is active, from [`TermEvent::AlternateScreen`].
    pub alt_screen: bool,
    /// The pointer shape the program asked for (OSC 22), from
    /// [`TermEvent::PointerShapeChanged`].
    pub pointer_shape: Option<PointerShape>,
    /// Set once the child exited.
    pub exit_status: Option<ExitStatus>,
    /// The painter's copy of the visible rows and its caches.
    pub render: PaneRender,
    /// Text being composed with an input method, shown at the cursor.
    pub preedit: Option<Preedit>,
    /// What the pane shows in the tab bar.
    pub chrome: PaneChrome,
    /// The program it was started with instead of the shell (`-e`, a
    /// layout's `command`), for saving it in a layout.
    pub launched: Option<Vec<OsString>>,
    /// When it last got the focus, a
    /// [`focus_stamp`](crate::sessions::focus_stamp) (0: never), for the
    /// jump-to-session picker's order.
    pub focused_at: u64,
    /// Text the triggers highlighted.
    highlights: Arc<Mutex<Highlights>>,
    /// The file the pane's program shows (the scrollback pager's),
    /// removed with the pane.
    pub temp_file: Option<TempFile>,
}

impl fmt::Debug for Pane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pane")
            .field("id", &self.id)
            .field("size", &self.size)
            .field("pid", &self.pty.child_pid())
            .finish_non_exhaustive()
    }
}

impl Pane {
    /// Start `launch` in a new terminal of `size`. `notify` hears about
    /// output, terminal events and the child's exit.
    pub fn spawn(
        id: PaneId,
        launch: &PaneLaunch,
        config: &Config,
        size: TermSize,
        notify: Arc<dyn Notify>,
    ) -> Result<Pane, SpawnError> {
        let term = Terminal::new(size, config::term_config(config));
        let (mouse_modes, alt_screen) = (term.mouse_modes(), term.is_alt_screen());
        let term = Arc::new(FairMutex::new(term));
        let (program, login_shell) = config::program(config, launch.command.as_deref());
        let options = spawn_options(config, program, login_shell, launch, size);
        let on_exit = {
            let notify = notify.clone();
            move |status| notify.exited(status)
        };
        let (pty, reader) = Pty::spawn(&options, on_exit)?;
        log::info!(
            "{id}: started {} (pid {})",
            options.command_line(),
            pty.child_pid()
        );
        let io = Arc::new(IoShared::default());
        let writer = pty.writer();
        let highlights = Arc::new(Mutex::new(Highlights::default()));
        let handler = OutputHandler::new(
            term.clone(),
            io.clone(),
            notify,
            Box::new(move |reply| {
                writer.write(reply);
            }),
        )
        .with_scanner(Scanner::new(highlights.clone()));
        let reader = io::spawn_reader(reader, handler).map_err(SpawnError::Thread)?;
        Ok(Pane {
            id,
            term,
            pty,
            io,
            reader: Some(reader),
            size,
            title: None,
            process_name: None,
            mouse_modes,
            alt_screen,
            pointer_shape: None,
            exit_status: None,
            render: PaneRender::default(),
            preedit: None,
            chrome: PaneChrome::default(),
            launched: launch.command.clone(),
            focused_at: 0,
            highlights,
            temp_file: None,
        })
    }

    /// The pane's id.
    pub fn id(&self) -> PaneId {
        self.id
    }

    /// The terminal.
    pub fn term(&self) -> &Arc<FairMutex<Terminal>> {
        &self.term
    }

    /// State shared with the reader thread.
    pub fn io(&self) -> &IoShared {
        &self.io
    }

    /// The terminal size.
    pub fn size(&self) -> TermSize {
        self.size
    }

    /// The directory for new panes started from this one: the one the
    /// shell reports (OSC 7) when it is on this machine and still exists,
    /// else the working directory of the pane's foreground program (or
    /// its shell). Over ssh the reported directory is remote, so new panes
    /// start where ssh was started.
    pub fn current_dir(&self) -> Option<PathBuf> {
        let reported = self.term.lock().working_directory().cloned();
        reported
            .filter(|wd| {
                let local = meltty_pty::host_name();
                is_local_host(wd.host.as_deref(), local.as_deref()) && wd.path.is_dir()
            })
            .map(|wd| wd.path)
            .or_else(|| self.pty.current_dir())
    }

    /// The name of the program in the foreground (`zsh`, `vim`, `ssh`):
    /// a job the shell runs, else the shell. `None` while the shell is
    /// still starting.
    pub fn foreground_name(&self) -> Option<String> {
        self.pty
            .foreground_job()
            .or_else(|| self.pty.shell_pid())
            .and_then(meltty_pty::process_name)
            .filter(|name| !platform::is_session_helper(name))
    }

    /// The job in the foreground (its process group), `None` while the
    /// shell is.
    pub fn foreground_job(&self) -> Option<u32> {
        self.pty.foreground_job()
    }

    /// The shell's process (past `login` on macOS), `None` once it is
    /// gone.
    pub fn shell_pid(&self) -> Option<u32> {
        self.pty.shell_pid()
    }

    /// The program in the foreground when it is not the shell: closing the
    /// pane would end it. `None` at the prompt.
    pub fn busy_program(&self) -> Option<String> {
        let pid = self.pty.foreground_job()?;
        let name = meltty_pty::process_name(pid).unwrap_or_else(|| "a program".to_owned());
        (!platform::is_session_helper(&name)).then_some(name)
    }

    /// The title to show for this pane: its name (`rename_pane`), else
    /// the one the program set, else the foreground program's name.
    pub fn display_title(&self) -> Option<&str> {
        self.named_title().or(self.process_name.as_deref())
    }

    /// The pane's name (`rename_pane`), else the title its program set.
    pub fn named_title(&self) -> Option<&str> {
        let present = |t: &&str| !t.trim().is_empty();
        let name = self.chrome.name.as_deref().filter(present);
        name.or_else(|| self.title.as_deref().filter(present))
    }

    /// Send input to the program. Never blocks.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        if !self.pty.write(bytes) {
            log::debug!("{}: input dropped, the pty is closed", self.id);
        }
    }

    /// Take the pending wake-up and copy what changed into the painter's
    /// snapshot (see [`paint::update_snapshot`]). Returns whether anything
    /// visible changed.
    pub fn update_snapshot(&mut self) -> bool {
        self.io.take_wake();
        let changed = paint::update_snapshot(&self.term, &mut self.render);
        let highlights = self.highlights.lock();
        let render = &mut self.render;
        decor::find_highlights(&render.snapshot, &highlights, &mut render.decor) || changed
    }

    /// Change the terminal at the main thread's request. Replies the
    /// terminal produces go to the program; other events are appended to
    /// `events` for the caller to handle.
    pub fn update<R>(&self, events: &mut Vec<TermEvent>, f: impl FnOnce(&mut Terminal) -> R) -> R {
        let mut term = self.term.lock();
        let result = f(&mut term);
        for event in term.drain_events() {
            match event {
                TermEvent::PtyWrite(reply) => self.write(reply),
                other => events.push(other),
            }
        }
        result
    }

    /// Resize the terminal (it reflows) and the PTY, which signals the
    /// program. Returns whether the size changed. The pane's watch takes
    /// what it prints next as its redraw ([`crate::watch::REDRAW_TIME`]).
    pub fn resize(&mut self, size: TermSize, events: &mut Vec<TermEvent>) -> bool {
        if size == self.size {
            return false;
        }
        self.size = size;
        self.chrome.watch.resized(Instant::now());
        self.update(events, |term| term.resize(size));
        if let Err(e) = self.pty.resize(pty_size(size)) {
            log::warn!("{}: cannot resize the pty: {e}", self.id);
        }
        log::debug!("{}: resized to {}x{}", self.id, size.cols, size.rows);
        true
    }

    /// Wait up to `timeout` for the reader thread to reach the end of the
    /// output after the child exited, so everything is parsed (snapshot
    /// mode). Returns whether it did; a grandchild may keep the terminal
    /// open.
    pub fn wait_reader(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while let Some(reader) = &self.reader {
            if reader.is_finished() {
                if let Some(reader) = self.reader.take() {
                    let _ = reader.join();
                }
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }
}

/// The PTY spawn options for a pane.
fn spawn_options(
    config: &Config,
    program: Program,
    login_shell: bool,
    launch: &PaneLaunch,
    size: TermSize,
) -> SpawnOptions {
    let terminal = &config.terminal;
    let mut options = SpawnOptions {
        program,
        login_shell,
        cwd: launch
            .cwd
            .clone()
            .or_else(|| terminal.working_directory.clone()),
        term: terminal.term.clone(),
        env: terminal
            .env
            .iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
        size: pty_size(size),
        // `icat` and `imgcat`, after the user's own directories.
        path_append: bin_dir::installed()
            .map(Path::to_path_buf)
            .into_iter()
            .collect(),
        ..SpawnOptions::default()
    };
    if terminal.shell_integration
        && let Some(dir) = shell_integration::installed()
    {
        shell_integration::inject(&mut options, dir, |name| std::env::var_os(name));
    }
    options
}

/// Whether `host` from an OSC 7 URL is this machine (`local`): no host,
/// `localhost`, or the same name up to the domain (`mac` and
/// `mac.local`), ignoring case.
pub(crate) fn is_local_host(host: Option<&str>, local: Option<&str>) -> bool {
    let first_label = |name: &str| name.split('.').next().unwrap_or("").to_ascii_lowercase();
    match host {
        None | Some("") => true,
        Some(host) if host.eq_ignore_ascii_case("localhost") => true,
        Some(host) => local.is_some_and(|local| first_label(host) == first_label(local)),
    }
}

/// The PTY size for a terminal size: cells plus the pixel size of exactly
/// the cell grid.
pub fn pty_size(size: TermSize) -> PtySize {
    PtySize::from_cells(
        size.cols,
        size.rows,
        u32::from(size.cell_width),
        u32::from(size.cell_height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::{Condvar, Mutex};

    #[derive(Default)]
    struct Exit {
        status: Mutex<Option<ExitStatus>>,
        cond: Condvar,
    }

    impl Notify for Exit {
        fn wake(&self) {}
        fn term_events(&self, _: Vec<meltty_term::TermEvent>) {}
        fn sync_hold(&self, _: Instant) {}
        fn exited(&self, status: ExitStatus) {
            *self.status.lock() = Some(status);
            self.cond.notify_all();
        }
    }

    #[test]
    fn reported_directories_on_this_machine() {
        let local = Some("Mac.local");
        assert!(is_local_host(None, local));
        assert!(is_local_host(Some(""), None));
        assert!(is_local_host(Some("LOCALHOST"), None));
        assert!(is_local_host(Some("mac"), local));
        assert!(is_local_host(Some("Mac.local"), local));
        assert!(!is_local_host(Some("server"), local));
        assert!(!is_local_host(Some("server.example.com"), local));
        assert!(!is_local_host(Some("mac"), None), "unknown local name");
    }

    #[test]
    fn new_panes_start_in_the_reported_directory() {
        let exit = Arc::new(Exit::default());
        let launch = PaneLaunch {
            command: Some(vec!["sleep".into(), "5".into()]),
            cwd: None,
        };
        let config = Config::default();
        let pane = Pane::spawn(PaneId::next(), &launch, &config, TermSize::new(20, 5), exit)
            .expect("spawn");
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let osc7 = format!("\x1b]7;file://localhost{}\x07", dir.display());
        pane.term().lock().advance(osc7.as_bytes());
        assert_eq!(pane.current_dir(), Some(dir));
        let remote = "\x1b]7;file://some-remote-server.example/tmp\x07";
        pane.term().lock().advance(remote.as_bytes());
        assert_ne!(
            pane.current_dir(),
            Some(PathBuf::from("/tmp")),
            "a remote directory is not used"
        );
    }

    #[test]
    fn runs_a_command_and_parses_its_output() {
        let exit = Arc::new(Exit::default());
        let launch = PaneLaunch {
            command: Some(
                ["printf", "\\033[1mhi\\033[0m there"]
                    .map(OsString::from)
                    .into(),
            ),
            cwd: None,
        };
        let size = TermSize {
            cols: 40,
            rows: 4,
            cell_width: 8,
            cell_height: 16,
        };
        let mut pane = Pane::spawn(
            PaneId::next(),
            &launch,
            &Config::default(),
            size,
            exit.clone(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut status = exit.status.lock();
        while status.is_none() && Instant::now() < deadline {
            exit.cond.wait_until(&mut status, deadline);
        }
        assert!(status.is_some_and(|s| s.success()), "{status:?}");
        drop(status);
        assert!(pane.wait_reader(Duration::from_secs(5)));
        let term = pane.term().lock();
        assert_eq!(term.grid().screen_row(0).unwrap().text(), "hi there");
        assert!(pane.io().take_wake());
    }

    #[test]
    fn command_line_launches_start_in_the_current_directory() {
        let mut config = Config::default();
        let here = std::env::current_dir().unwrap();
        let launch = PaneLaunch::from_cli(None, None, &config);
        assert_eq!(launch.cwd.as_deref(), Some(here.as_path()));
        let explicit = PaneLaunch::from_cli(None, Some("/tmp".into()), &config);
        assert_eq!(explicit.cwd.as_deref(), Some(std::path::Path::new("/tmp")));
        config.terminal.working_directory = Some("/var".into());
        assert_eq!(PaneLaunch::from_cli(None, None, &config).cwd, None);
    }

    #[test]
    fn busy_program_names_the_foreground_job() {
        let exit = Arc::new(Exit::default());
        let shell = |script: &str| PaneLaunch {
            command: Some(["/bin/sh", "-c", script].map(OsString::from).into()),
            cwd: None,
        };
        let config = Config::default();
        let size = TermSize::new(20, 5);
        // Job control on: `sleep` runs as the foreground job.
        let busy = Pane::spawn(
            PaneId::next(),
            &shell("set -m; sleep 30"),
            &config,
            size,
            exit.clone(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        // Between its fork and its exec the job is a copy of `sh`.
        while busy.busy_program().as_deref() != Some("sleep") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(busy.busy_program().as_deref(), Some("sleep"));
        // The program itself in the foreground is not "busy".
        let idle = Pane::spawn(PaneId::next(), &shell("read _"), &config, size, exit).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(idle.busy_program(), None);
    }

    #[test]
    fn pane_ids_are_unique() {
        assert_ne!(PaneId::next(), PaneId::next());
    }
}
