//! Writing to the child through the writer thread.

mod common;

use std::time::{Duration, Instant};

use common::{sh, spawn};
use meltty_pty::{ExitStatus, Program, SpawnOptions};

#[test]
fn round_trip_through_cat() {
    let s = sh("stty -echo; printf READY; exec cat");
    s.wait_for("READY");
    assert!(s.pty().write("hello\n"));
    assert!(s.pty().write(b"bytes too\n".as_slice()));
    s.wait_for("hello\r\nbytes too\r\n");
}

#[test]
fn terminal_echoes_and_shell_reads_a_line() {
    let s = sh("printf READY; read line; printf 'got:%s' \"$line\"");
    s.wait_for("READY");
    s.pty().write("typed\n");
    let text = s.wait_for("got:typed");
    // The line discipline echoed the input before the shell read it.
    assert!(text.contains("typed\r\n"), "{text:?}");
    assert_eq!(s.wait_exit(), ExitStatus::Exited(0));
}

#[test]
fn writes_from_clones_arrive_in_order() {
    let s = sh("stty -echo; printf READY; exec cat");
    s.wait_for("READY");
    let writer = s.pty().writer();
    for word in ["one ", "two ", "three\n"] {
        assert!(writer.clone().write(word));
    }
    s.wait_for("one two three\r\n");
}

#[test]
fn large_write_round_trips_exactly() {
    // Raw mode: no echo, no line editing, no output processing, so what
    // `cat` gets is exactly what it writes back. 1 MiB is far more than the
    // kernel's input queue, so the writer has to wait for `cat` repeatedly.
    let s = sh("stty raw -echo; printf READY; exec cat");
    s.wait_for("READY");
    let payload: Vec<u8> = (0..1 << 20)
        .map(|i: u32| b"abcdefghijklmnopqrstuvwxyz0123456789\n"[(i % 37) as usize])
        .collect();
    assert!(s.pty().write(payload.clone()));
    let expected_len = "READY".len() + payload.len();
    s.wait_until(|text| text.len() >= expected_len)
        .expect("all bytes echoed back");
    let text = s.text();
    assert_eq!(&text.as_bytes()["READY".len()..], payload.as_slice());
}

#[test]
fn write_does_not_block_when_the_child_does_not_read() {
    let s = sh("printf READY; sleep 30");
    s.wait_for("READY");
    let start = Instant::now();
    for _ in 0..64 {
        assert!(s.pty().write(vec![b'x'; 64 * 1024]));
    }
    assert!(start.elapsed() < Duration::from_secs(1));
    // The writer is stuck waiting for the full input queue; closing must
    // still be quick.
    let mut s = s;
    let start = Instant::now();
    drop(s.pty.take());
    assert!(start.elapsed() < Duration::from_secs(1));
    s.join_reader();
}

#[test]
fn write_after_close_reports_failure() {
    let mut s = sh("sleep 30");
    let writer = s.pty().writer();
    assert!(writer.write("still open"));
    drop(s.pty.take());
    assert!(!writer.write("closed"));
    // Empty writes are accepted no-ops.
    assert!(writer.write(""));
}

#[test]
fn login_shell_gets_dash_argv0() {
    // Through `login` on macOS, with argv[0] "-sh" elsewhere; either way the
    // shell sees a leading dash in $0, which makes it a login shell.
    let options = SpawnOptions {
        program: Program::Shell("/bin/sh".into()),
        ..SpawnOptions::default()
    };
    let s = spawn(&options);
    s.pty()
        .write("stty -echo; printf 'arg0=[%s]\\n' \"$0\"; exit 7\n");
    let text = s.wait_for("arg0=[-sh]");
    assert!(!text.contains("Last login"), "login banner shown: {text:?}");
    // macOS login(1) waits for the shell and exits 0 whatever its status.
    let expected = if cfg!(target_os = "macos") { 0 } else { 7 };
    assert_eq!(s.wait_exit(), ExitStatus::Exited(expected));
}
