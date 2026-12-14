//! The PTY handle: spawning, the child waiter and shutdown.

use std::ffi::OsStr;
use std::fmt;
use std::io::{self, PipeReader, PipeWriter};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::reader::PtyReader;
use crate::writer::{self, PtyWriter};
use crate::{ExitStatus, PtySize, SpawnOptions, process, sys};

/// How long the exit notification waits for the reader to deliver the
/// child's last output, so that "process exited" is reported after it. Only
/// matters when another process keeps the terminal open after the child
/// exited (a background job), or when the reader is slow.
const EXIT_OUTPUT_GRACE: Duration = Duration::from_millis(100);

/// How long a closed [`Pty`]'s child gets to exit after `SIGHUP` before it
/// is killed with `SIGKILL`.
pub const DEFAULT_KILL_GRACE: Duration = Duration::from_secs(3);

/// Why spawning a PTY failed.
#[derive(Debug, thiserror::Error)]
pub enum SpawnError {
    /// No pseudo-terminal could be allocated.
    #[error("cannot open a pseudo-terminal")]
    OpenPty(#[source] io::Error),
    /// The program could not be started (not found, not executable, …).
    #[error("cannot start {command}")]
    Spawn {
        /// The command line, for messages.
        command: String,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
    /// A helper thread could not be started.
    #[error("cannot start a PTY thread")]
    Thread(#[source] io::Error),
}

/// State shared by the [`Pty`] handle, its reader, writer and the child
/// waiter thread.
///
/// The master descriptor is deliberately not part of it: only the handle,
/// the reader and the writer hold it (as `Arc<OwnedFd>`), so it closes as
/// soon as they are gone, while the waiter may live on. That matters on
/// macOS, where an exiting session leader waits in the kernel until its
/// pending terminal output has drained (`ttywait`): a master that stays
/// open but is no longer read would keep the child from ever finishing its
/// exit, and the waiter from ever reporting it.
pub(crate) struct Shared {
    /// The child's pid, which is also its process group and session id.
    pub(crate) pid: libc::pid_t,
    pub(crate) state: Mutex<State>,
    /// Notified whenever `state` changes.
    pub(crate) changed: Condvar,
    /// Read end of the shutdown pipe. It becomes readable (EOF) when the
    /// write end is dropped by [`Shared::shut_down`], which wakes every
    /// thread polling it.
    pub(crate) shutdown_rx: PipeReader,
    shutdown_tx: Mutex<Option<PipeWriter>>,
}

#[derive(Default)]
pub(crate) struct State {
    /// Set once the child has been reaped. From then on its pid may be
    /// reused by an unrelated process and must never be signalled again.
    pub(crate) exit: Option<ExitStatus>,
    /// The reader has delivered its last chunk (EOF, shutdown or error).
    pub(crate) output_done: bool,
    /// [`Shared::shut_down`] ran.
    pub(crate) closed: bool,
}

impl Shared {
    /// Whether the PTY has been shut down.
    pub(crate) fn is_closed(&self) -> bool {
        self.state.lock().closed
    }

    /// Records that the reader delivered its last output.
    pub(crate) fn finish_output(&self) {
        self.state.lock().output_done = true;
        self.changed.notify_all();
    }

    /// Hangs up, like the kernel does when a terminal goes away: `SIGHUP`
    /// then `SIGCONT` (so stopped processes act on it) to the child's
    /// process group, the `foreground` process group and the `shell` behind
    /// `login`. Then wakes the IO threads so they end.
    ///
    /// Returns whether the child was still running. Idempotent: later calls
    /// do nothing and return `false`.
    fn shut_down(&self, foreground: Option<libc::pid_t>, shell: Option<libc::pid_t>) -> bool {
        let mut state = self.state.lock();
        if state.closed {
            return false;
        }
        state.closed = true;
        // Signal under the lock: while the child is not reaped its pid (and
        // so its process group id) cannot be reused. The foreground group
        // was just read from the terminal; the shell is checked to still be
        // the child's child.
        let running = state.exit.is_none();
        if running {
            let foreground = foreground.filter(|&pgrp| pgrp != self.pid);
            let shell =
                shell.filter(|&pid| pid != self.pid && sys::parent_pid(pid) == Some(self.pid));
            for signal in [libc::SIGHUP, libc::SIGCONT] {
                sys::signal_group(self.pid, signal);
                if let Some(pgrp) = foreground {
                    sys::signal_group(pgrp, signal);
                }
                if let Some(pid) = shell {
                    sys::signal_process(pid, signal);
                }
            }
        }
        drop(state);
        self.changed.notify_all();
        // Dropping the write end makes the read end readable for every poller.
        self.shutdown_tx.lock().take();
        running
    }

    /// Kills the child's process group with `SIGKILL` unless the child
    /// exits within `grace`.
    fn kill_after(&self, grace: Duration) {
        let deadline = Instant::now() + grace;
        let mut state = self.state.lock();
        while state.exit.is_none() {
            if self.changed.wait_until(&mut state, deadline).timed_out() {
                if state.exit.is_none() {
                    log::debug!("pid {} ignored SIGHUP, killing it", self.pid);
                    sys::signal_group(self.pid, libc::SIGKILL);
                }
                return;
            }
        }
    }
}

/// A child process running in a pseudo-terminal.
///
/// Created by [`Pty::spawn`], which also returns the [`PtyReader`] for the
/// child's output. Behind the handle run two helper threads: the writer
/// (see [`Pty::writer`]) and the child waiter, which reaps the child and
/// reports its exit.
///
/// Dropping the handle (or [`Pty::close`]) hangs up the terminal like
/// closing a terminal window does: `SIGHUP` goes to the child's process
/// group, the foreground job and the shell, the reader and writer stop, and
/// the master side is closed once they are gone. A child still running
/// [`DEFAULT_KILL_GRACE`] later is killed with `SIGKILL`. Dropping never
/// blocks on the child.
pub struct Pty {
    master: Arc<OwnedFd>,
    shared: Arc<Shared>,
    writer: PtyWriter,
    writer_thread: Option<JoinHandle<()>>,
    /// The child is `login(1)`, which forks the shell and waits for it.
    via_login: bool,
    /// The shell's pid once known (with `login`, its child).
    shell_pid: OnceLock<libc::pid_t>,
}

impl fmt::Debug for Pty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pty")
            .field("pid", &self.shared.pid)
            .field("exit", &self.exit_status())
            .finish_non_exhaustive()
    }
}

impl Pty {
    /// Opens a PTY of `options.size` and starts the program described by
    /// `options` in it, as the leader of a new session with the PTY as its
    /// controlling terminal.
    ///
    /// `on_exit` is called once, on the waiter thread, with the child's
    /// exit status after it ended and was reaped. It is delayed by up to
    /// 100 ms until the reader has delivered the last output, so a
    /// "process exited" message comes after the child's final words. It is
    /// called even if the [`Pty`] was dropped in the meantime (the child is
    /// then usually killed by `SIGHUP`). When a login shell is started
    /// through `login(1)` on macOS, the status is `login`'s: it exits 0 after
    /// the shell, whatever the shell's status was.
    ///
    /// The returned [`PtyReader`] must be run (on a thread of the caller's
    /// choice) to receive the child's output; until it is, the child blocks
    /// once the kernel's PTY buffer is full.
    pub fn spawn(
        options: &SpawnOptions,
        on_exit: impl FnOnce(ExitStatus) + Send + 'static,
    ) -> Result<(Pty, PtyReader), SpawnError> {
        let command = options.command_line();
        let via_login = Path::new(&command.program).file_name() == Some(OsStr::new("login"));
        let cwd = options.working_directory();
        let env = options.environment_from(std::env::vars_os(), &cwd);
        log::debug!("spawning {command} in {}", cwd.display());

        let (master, slave) = sys::open_pty(options.size).map_err(SpawnError::OpenPty)?;
        let (shutdown_rx, shutdown_tx) = io::pipe().map_err(SpawnError::OpenPty)?;

        let mut cmd = Command::new(&command.program);
        cmd.args(&command.args)
            .env_clear()
            .envs(env)
            .current_dir(&cwd);
        if let Some(arg0) = &command.arg0 {
            cmd.arg0(arg0);
        }
        let stdio = || slave.try_clone().map(Stdio::from);
        cmd.stdin(stdio().map_err(SpawnError::OpenPty)?)
            .stdout(stdio().map_err(SpawnError::OpenPty)?)
            .stderr(stdio().map_err(SpawnError::OpenPty)?);
        let mut sweep = sys::FdSweep::new();
        // SAFETY: `child_setup` only calls async-signal-safe functions and
        // does not allocate (the sweep's buffer was allocated above).
        unsafe {
            cmd.pre_exec(move || sys::child_setup(&mut sweep));
        }
        let child = cmd.spawn().map_err(|source| SpawnError::Spawn {
            command: command.to_string(),
            source,
        })?;
        // The parent must not keep the slave open, or reading the master
        // would never report EOF after the child is gone.
        drop(cmd);
        drop(slave);
        // `Child` neither kills nor reaps on drop; the waiter thread reaps.
        let pid = libc::pid_t::try_from(child.id()).expect("pid fits pid_t");
        drop(child);

        let master = Arc::new(master);
        let shared = Arc::new(Shared {
            pid,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            shutdown_rx,
            shutdown_tx: Mutex::new(Some(shutdown_tx)),
        });

        let waiter = {
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name("meltty-pty-wait".into())
                .spawn(move || wait_for_child(&shared, on_exit))
        };
        if let Err(err) = waiter {
            // Nothing would ever reap the child: kill and reap it here.
            sys::signal_group(pid, libc::SIGKILL);
            let _ = sys::reap(pid);
            return Err(SpawnError::Thread(err));
        }

        let (writer, input) = writer::channel();
        let writer_thread = {
            let master = Arc::clone(&master);
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name("meltty-pty-write".into())
                .spawn(move || writer::write_loop(&master, &shared, &input))
        };
        let writer_thread = match writer_thread {
            Ok(thread) => thread,
            Err(err) => {
                // The waiter reaps the child once the hangup killed it.
                shared.shut_down(None, None);
                return Err(SpawnError::Thread(err));
            }
        };

        let reader = PtyReader::new(Arc::clone(&master), Arc::clone(&shared));
        let pty = Pty {
            master,
            shared,
            writer,
            writer_thread: Some(writer_thread),
            via_login,
            shell_pid: OnceLock::new(),
        };
        Ok((pty, reader))
    }

    /// A handle for writing to the child's input, see [`PtyWriter`].
    pub fn writer(&self) -> PtyWriter {
        self.writer.clone()
    }

    /// Queues `bytes` for the child's input, see [`PtyWriter::write`].
    pub fn write(&self, bytes: impl Into<Vec<u8>>) -> bool {
        self.writer.write(bytes)
    }

    /// The pid of the spawned process (on macOS `login`, see
    /// [`SpawnOptions::command_line`]). It is also the id of the child's
    /// session and process group.
    pub fn child_pid(&self) -> u32 {
        u32::try_from(self.shared.pid).expect("pids are positive")
    }

    /// The process group in the foreground of the terminal (`tcgetpgrp` on
    /// the master), identified by its leader's pid: the shell while it waits
    /// at the prompt, otherwise the job it runs (`vim`, or the first process
    /// of a pipeline). `None` once the session has ended.
    ///
    /// Pass it to [`process_name`](crate::process_name) for tab titles and
    /// to [`process_cwd`](crate::process_cwd) for its working directory.
    pub fn foreground_pid(&self) -> Option<u32> {
        sys::foreground_pgrp(&self.master).and_then(|pgrp| u32::try_from(pgrp).ok())
    }

    /// The shell's pid: the child itself, or, when the child is `login(1)`
    /// (macOS login shells), the shell `login` started. `None` while `login`
    /// has not started it yet.
    pub fn shell_pid(&self) -> Option<u32> {
        let pid = if self.via_login {
            match self.shell_pid.get() {
                Some(&pid) => pid,
                None => {
                    let pid = sys::first_child(self.shared.pid)?;
                    *self.shell_pid.get_or_init(|| pid)
                }
            }
        } else {
            self.shared.pid
        };
        u32::try_from(pid).ok()
    }

    /// The foreground job when it is not the shell: what to name in an "a
    /// process is still running, close anyway?" prompt. `None` while the
    /// shell (or `login` before it) has the foreground, and once the session
    /// has ended.
    ///
    /// Shells only move jobs into the foreground when job control is on,
    /// which it is for interactive shells. A
    /// [`Program::Command`](crate::Program::Command) is the child itself, so
    /// this is `None` for it unless it runs jobs of its own.
    pub fn foreground_job(&self) -> Option<u32> {
        let foreground = self.foreground_pid()?;
        if foreground == self.child_pid() || Some(foreground) == self.shell_pid() {
            return None;
        }
        Some(foreground)
    }

    /// The working directory for a new pane or tab "in the same directory":
    /// the foreground process's, else the shell's. Prefer the directory the
    /// shell reports with OSC 7 when there is one: it keeps symlinks and
    /// works over ssh.
    pub fn current_dir(&self) -> Option<PathBuf> {
        self.foreground_pid()
            .and_then(process::process_cwd)
            .or_else(|| self.shell_pid().and_then(process::process_cwd))
    }

    /// Changes the terminal size. The kernel sends `SIGWINCH` to the
    /// foreground process group when the size actually changed.
    ///
    /// Build the size with [`PtySize::from_cells`] so `ws_xpixel` and
    /// `ws_ypixel` describe exactly the cell grid: image tools (kitty
    /// graphics, sixel, iTerm2 images) derive the cell size from them.
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        sys::set_winsize(&self.master, size)
    }

    /// The terminal size as the kernel has it.
    pub fn size(&self) -> io::Result<PtySize> {
        sys::get_winsize(&self.master)
    }

    /// The child's exit status, once it has exited and was reaped.
    pub fn exit_status(&self) -> Option<ExitStatus> {
        self.shared.state.lock().exit
    }

    /// Waits up to `timeout` for the child to exit. Returns its status, or
    /// `None` if it is still running.
    pub fn wait_exit(&self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.state.lock();
        while state.exit.is_none() {
            if self
                .shared
                .changed
                .wait_until(&mut state, deadline)
                .timed_out()
            {
                break;
            }
        }
        state.exit
    }

    /// Hangs up the terminal, see the type documentation. Equivalent to
    /// dropping the handle.
    pub fn close(self) {
        drop(self);
    }

    /// Like [`Pty::close`], with `grace` instead of [`DEFAULT_KILL_GRACE`]
    /// before a child that ignores `SIGHUP` is killed.
    pub fn close_with_grace(mut self, grace: Duration) {
        self.hang_up(grace);
    }

    fn hang_up(&mut self, kill_grace: Duration) {
        let foreground = sys::foreground_pgrp(&self.master);
        let shell = if self.via_login {
            self.shell_pid()
                .and_then(|pid| libc::pid_t::try_from(pid).ok())
        } else {
            None
        };
        let running = self.shared.shut_down(foreground, shell);
        self.writer.wake();
        // Quick: the writer is either waiting for the queue (just woken) or
        // polling the shutdown pipe (just closed).
        if let Some(thread) = self.writer_thread.take() {
            let _ = thread.join();
        }
        if running {
            let shared = Arc::clone(&self.shared);
            let killer = thread::Builder::new()
                .name("meltty-pty-kill".into())
                .spawn(move || shared.kill_after(kill_grace));
            if let Err(err) = killer {
                log::warn!("cannot start the SIGKILL timer: {err}");
            }
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.hang_up(DEFAULT_KILL_GRACE);
    }
}

/// The child waiter thread: blocks until the child exits, reaps it, waits
/// briefly for the reader to drain the last output and reports the exit.
fn wait_for_child(shared: &Shared, on_exit: impl FnOnce(ExitStatus)) {
    let waited = sys::wait_until_exited(shared.pid);
    let status = {
        let mut state = shared.state.lock();
        let status = match waited.and_then(|()| sys::reap(shared.pid)) {
            Ok(status) => status,
            Err(err) => {
                // ECHILD: someone else reaped it (SIGCHLD ignored, or a
                // `waitpid(-1)` elsewhere in the process).
                log::warn!("cannot collect exit status of pid {}: {err}", shared.pid);
                ExitStatus::Unknown
            }
        };
        state.exit = Some(status);
        status
    };
    shared.changed.notify_all();
    log::debug!("pid {} {status}", shared.pid);

    let deadline = Instant::now() + EXIT_OUTPUT_GRACE;
    let mut state = shared.state.lock();
    while !state.output_done {
        if shared.changed.wait_until(&mut state, deadline).timed_out() {
            break;
        }
    }
    drop(state);
    on_exit(status);
}
