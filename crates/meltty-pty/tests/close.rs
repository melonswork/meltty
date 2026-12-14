//! Closing a PTY: hangup and threads that end.

mod common;

use common::sh;
use meltty_pty::{ExitStatus, ReadEnd};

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
