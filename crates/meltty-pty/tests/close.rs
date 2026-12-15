//! Closing a PTY: hangup, escalation and threads that end.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::{TIMEOUT, sh, spawn};
use meltty_pty::{ExitStatus, Program, ReadEnd, SpawnOptions};

fn signaled(signal: i32) -> ExitStatus {
    ExitStatus::Signaled {
        signal,
        core_dumped: false,
    }
}

/// A unique path in the temp directory, removed on drop.
struct TempPath(PathBuf);

impl TempPath {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("meltty-pty-test-{}-{name}", std::process::id())))
    }

    fn wait_for_file(&self) -> String {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Ok(text) = std::fs::read_to_string(&self.0)
                && !text.is_empty()
            {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "{} never written",
                self.0.display()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn close_returns_immediately() {
    let mut s = sh("trap '' HUP; printf READY; while :; do sleep 0.05; done");
    s.wait_for("READY");
    let start = Instant::now();
    s.pty
        .take()
        .unwrap()
        .close_with_grace(Duration::from_millis(300));
    assert!(start.elapsed() < Duration::from_millis(250));
    assert_eq!(s.join_reader(), ReadEnd::Closed);
    assert_eq!(s.wait_exit(), signaled(libc::SIGKILL));
}

#[test]
fn child_ignoring_sighup_is_killed_after_the_grace_period() {
    let mut s = sh("trap '' HUP; printf READY; while :; do sleep 0.05; done");
    s.wait_for("READY");
    s.pty
        .take()
        .unwrap()
        .close_with_grace(Duration::from_millis(100));
    assert_eq!(s.wait_exit(), signaled(libc::SIGKILL));
}

#[test]
fn child_that_exits_on_sighup_is_not_killed() {
    let mut s = sh("trap 'exit 3' HUP; printf READY; while :; do sleep 0.05; done");
    s.wait_for("READY");
    s.pty
        .take()
        .unwrap()
        .close_with_grace(Duration::from_secs(5));
    let start = Instant::now();
    assert_eq!(s.wait_exit(), ExitStatus::Exited(3));
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn foreground_job_is_hung_up_even_if_the_shell_survives() {
    // The outer shell handles SIGHUP and keeps running; the job in the
    // foreground (its own process group, thanks to `set -m`) must get the
    // hangup anyway, as it would from the kernel.
    let marker = TempPath::new("foreground-hup");
    let script = format!(
        "trap ':' HUP; set -m; \
         sh -c 'trap \"printf hup > {marker}; exit 0\" HUP; printf READY; \
         while :; do sleep 0.05; done'; \
         while :; do sleep 0.05; done",
        marker = marker.0.display()
    );
    let mut s = sh(&script);
    s.wait_for("READY");
    // Wait until the inner shell owns the foreground.
    let deadline = Instant::now() + TIMEOUT;
    while s.pty().foreground_job().is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let start = Instant::now();
    s.pty
        .take()
        .unwrap()
        .close_with_grace(Duration::from_secs(2));
    assert_eq!(marker.wait_for_file(), "hup");
    // Long before the outer shell is killed (which would hang up the
    // foreground group too).
    assert!(start.elapsed() < Duration::from_secs(1));
    // The outer shell survived SIGHUP: it was killed after the grace, or
    // it gave up by itself when it could not take the hung-up terminal
    // back from the job (dash exits with status 2).
    let status = s.wait_exit();
    assert!(
        status == signaled(libc::SIGKILL) || matches!(status, ExitStatus::Exited(_)),
        "{status}"
    );
}

#[test]
fn closing_a_login_shell_ends_the_session_quickly() {
    let options = SpawnOptions {
        program: Program::Shell("/bin/sh".into()),
        ..SpawnOptions::default()
    };
    let mut s = spawn(&options);
    s.pty().write("stty -echo; printf 'READY\\n'\n");
    s.wait_for("READY\r\n");
    let start = Instant::now();
    s.pty.take().unwrap().close();
    let status = s.wait_exit();
    // Well within DEFAULT_KILL_GRACE: the hangup, not SIGKILL, ended it.
    assert!(start.elapsed() < Duration::from_secs(2), "{status}");
    assert_ne!(status, signaled(libc::SIGKILL));
    assert_eq!(s.join_reader(), ReadEnd::Closed);
}

#[test]
fn closing_after_exit_does_not_signal() {
    let mut s = sh("exit 5");
    assert_eq!(s.wait_exit(), ExitStatus::Exited(5));
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    // Nothing left to signal: the child's pid may already belong to
    // another process.
    s.pty.take().unwrap().close();
}

#[test]
fn child_writing_after_the_hangup_can_still_exit() {
    // The trap writes to the terminal after the reader has stopped. On macOS
    // the exiting session leader then waits for that output to drain, which
    // only ends when the master is closed.
    let mut s = sh("trap 'printf bye; exit 3' HUP; printf READY; while :; do sleep 0.05; done");
    s.wait_for("READY");
    s.pty.take().unwrap().close();
    assert_eq!(s.join_reader(), ReadEnd::Closed);
    assert_eq!(s.wait_exit(), ExitStatus::Exited(3));
}
