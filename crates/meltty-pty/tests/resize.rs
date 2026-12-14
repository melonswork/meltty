//! Resizing the PTY.

mod common;

use common::{sh, sh_options, spawn};
use meltty_pty::{PtySize, SpawnOptions};

#[test]
fn resize_is_reflected_in_stty_size() {
    let s = sh("stty -echo; stty size; read _; stty size");
    s.wait_for("24 80\r\n");
    s.pty().resize(PtySize::new(132, 50)).unwrap();
    s.pty().write("\n");
    s.wait_for("24 80\r\n50 132\r\n");
}

#[test]
fn resize_signals_the_foreground_process() {
    let s = sh("trap 'stty size; exit 0' WINCH; stty -echo; printf READY; \
         while :; do sleep 0.02; done");
    s.wait_for("READY");
    s.pty().resize(PtySize::new(100, 30)).unwrap();
    s.wait_for("30 100");
}

#[test]
fn pixel_size_round_trips() {
    let options = SpawnOptions {
        size: PtySize::from_cells(80, 24, 9, 18),
        ..sh_options("sleep 5")
    };
    let s = spawn(&options);
    assert_eq!(s.pty().size().unwrap(), PtySize::from_cells(80, 24, 9, 18));
    let size = PtySize::from_cells(120, 40, 14, 28);
    s.pty().resize(size).unwrap();
    let got = s.pty().size().unwrap();
    assert_eq!(got, size);
    assert_eq!(got.cell_size(), Some((14, 28)));
}
