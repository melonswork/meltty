//! Spawning children in a PTY and reading their output.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::{TIMEOUT, sh, sh_options, spawn};
use meltty_pty::{ExitStatus, Program, Pty, PtySize, ReadEnd, SpawnError, SpawnOptions};

#[test]
fn reads_printf_output() {
    let mut s = sh("printf 'hello\\nworld'");
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    // The terminal's output processing turns \n into \r\n.
    assert_eq!(s.text(), "hello\r\nworld");
    assert_eq!(s.wait_exit(), ExitStatus::Exited(0));
}

#[test]
fn reports_exit_code() {
    let s = sh("exit 42");
    assert_eq!(s.wait_exit(), ExitStatus::Exited(42));
    assert_eq!(s.pty().exit_status(), Some(ExitStatus::Exited(42)));
}

#[test]
fn reports_killing_signal() {
    let s = sh("kill -TERM $$");
    assert_eq!(
        s.wait_exit(),
        ExitStatus::Signaled {
            signal: libc::SIGTERM,
            core_dumped: false
        }
    );
}

#[test]
fn wait_exit_times_out_while_running() {
    let s = sh("sleep 5");
    assert_eq!(s.pty().wait_exit(Duration::from_millis(20)), None);
    assert_eq!(s.pty().exit_status(), None);
}

#[test]
fn exit_is_reported_after_the_last_output() {
    let mut s = sh("printf 'last words'");
    let status = s.wait_exit();
    // The callback waited for the reader to deliver everything.
    assert_eq!(s.text(), "last words");
    assert!(status.success());
    assert_eq!(s.join_reader(), ReadEnd::Eof);
}

#[test]
fn large_output_arrives_complete() {
    // 4 MiB, more than the reader's buffer and the kernel's PTY buffer.
    let mut s = sh("head -c 4194304 /dev/zero | tr '\\0' x");
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    let text = s.text();
    assert_eq!(text.len(), 4 << 20);
    assert!(text.bytes().all(|b| b == b'x'));
}

#[test]
fn child_has_a_controlling_terminal() {
    // `tty` prints the slave's path only when stdin is a terminal; the
    // session id equals the child's pid because it is a session leader.
    let mut s = sh("tty; ps -o sess= -o pgid= -p $$");
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    let text = s.text();
    let pid = s.pty().child_pid();
    let mut lines = text.lines();
    assert!(lines.next().unwrap().starts_with("/dev/"), "{text:?}");
    let ids: Vec<u32> = lines
        .next()
        .unwrap()
        .split_whitespace()
        .map(|id| id.parse().unwrap())
        .collect();
    // macOS `ps` cannot show session ids (prints 0); the pgid works on both.
    assert_eq!(ids.last(), Some(&pid), "{text:?}");
}

#[test]
fn stdin_stdout_stderr_are_the_terminal() {
    let mut s = sh("test -t 0 && test -t 1 && test -t 2 && printf yes");
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    assert_eq!(s.text(), "yes");
}

#[test]
fn initial_size_is_applied() {
    let options = SpawnOptions {
        size: PtySize::from_cells(132, 43, 8, 16),
        ..sh_options("stty size")
    };
    let mut s = spawn(&options);
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    assert_eq!(s.text().trim(), "43 132");
}

#[test]
fn starts_in_requested_directory() {
    let dir = std::env::temp_dir().canonicalize().unwrap();
    let options = SpawnOptions {
        cwd: Some(dir.clone()),
        ..sh_options("pwd -P; printf '%s' \"$PWD\"")
    };
    let mut s = spawn(&options);
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    let text = s.text();
    let mut lines = text.lines();
    assert_eq!(PathBuf::from(lines.next().unwrap()), dir);
    assert_eq!(PathBuf::from(lines.next().unwrap()), dir);
}

#[test]
fn missing_directory_falls_back_to_home() {
    let options = SpawnOptions {
        cwd: Some("/no/such/directory/anywhere".into()),
        ..sh_options("pwd -P")
    };
    let mut s = spawn(&options);
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    let home = PathBuf::from(std::env::var_os("HOME").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(PathBuf::from(s.text().trim()), home);
}

#[test]
fn sets_terminal_environment() {
    let options = SpawnOptions {
        term: "xterm-meltty".into(),
        term_program_version: "9.8.7".into(),
        env: vec![("MELTTY_TEST_EXTRA".into(), "extra value".into())],
        ..sh_options(
            "printf '%s|%s|%s|%s|%s|%s' \"$TERM\" \"$COLORTERM\" \"$TERM_PROGRAM\" \
             \"$TERM_PROGRAM_VERSION\" \"$MELTTY_TEST_EXTRA\" \"${TMUX-unset}\"",
        )
    };
    let mut s = spawn(&options);
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    assert_eq!(
        s.text(),
        "xterm-meltty|truecolor|meltty|9.8.7|extra value|unset"
    );
}

#[test]
fn env_remove_drops_variables() {
    let options = SpawnOptions {
        env_remove: vec!["COLORTERM".into(), "HOME".into()],
        ..sh_options("printf '%s|%s' \"${COLORTERM-unset}\" \"${HOME-unset}\"")
    };
    let mut s = spawn(&options);
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    assert_eq!(s.text(), "unset|unset");
}

#[test]
fn signals_are_not_inherited_as_ignored() {
    // The test harness ignores SIGPIPE (std does); the child must start
    // with default dispositions, so `trap` lists nothing ignored.
    let mut s = sh("trap");
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    assert_eq!(s.text(), "");
}

#[test]
fn no_descriptors_leak_into_the_child() {
    // A descriptor opened without close-on-exec in the parent must not
    // reach the child (only 0, 1 and 2 are expected).
    // SAFETY: plain dup of stderr, closed below.
    let leaked = unsafe { libc::dup(2) };
    assert!(leaked > 2);
    let script = format!("if [ -e /dev/fd/{leaked} ]; then printf leaked; else printf clean; fi");
    let mut s = sh(&script);
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    // SAFETY: closing the descriptor duplicated above.
    unsafe { libc::close(leaked) };
    assert_eq!(s.text(), "clean");
}

#[test]
fn spawn_error_names_the_command() {
    let options = SpawnOptions {
        program: Program::Command {
            program: "/definitely/not/a/program".into(),
            args: vec![],
        },
        ..SpawnOptions::default()
    };
    let err = Pty::spawn(&options, |_| {}).unwrap_err();
    assert!(
        matches!(&err, SpawnError::Spawn { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
    );
    assert_eq!(err.to_string(), "cannot start /definitely/not/a/program");
}

#[test]
fn program_is_looked_up_in_path() {
    let options = SpawnOptions {
        program: Program::Command {
            program: "printf".into(),
            args: vec!["found".into()],
        },
        ..SpawnOptions::default()
    };
    let mut s = spawn(&options);
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    assert_eq!(s.text(), "found");
}

#[test]
fn close_hangs_up_the_child() {
    let mut s = sh("printf ready; sleep 30");
    s.wait_for("ready");
    s.pty.take().unwrap().close();
    assert_eq!(s.join_reader(), ReadEnd::Closed);
    assert_eq!(
        s.exit.recv_timeout(TIMEOUT).unwrap(),
        ExitStatus::Signaled {
            signal: libc::SIGHUP,
            core_dumped: false
        }
    );
}

#[test]
fn drop_stops_the_reader_while_output_is_pending() {
    // The child survives SIGHUP and only stops once its writes fail, which
    // they do as soon as the master is closed.
    let mut s = sh("trap '' HUP; while printf 'spam '; do :; done; exit 4");
    s.wait_for("spam");
    drop(s.pty.take());
    assert_eq!(s.join_reader(), ReadEnd::Closed);
    assert_eq!(s.wait_exit(), ExitStatus::Exited(4));
}
