//! Variables describing the terminal meltty was started from do not reach
//! the child. This binary holds a single test because it changes the
//! process environment.

mod common;

use common::sh;
use meltty_pty::ReadEnd;

#[test]
fn parent_terminal_variables_are_removed() {
    let inherited = [
        ("TERM_SESSION_ID", "w0t0p0:1234"),
        ("ITERM_SESSION_ID", "w0t0p0:1234"),
        ("ITERM_PROFILE", "Default"),
        ("KITTY_WINDOW_ID", "3"),
        ("KITTY_PID", "999"),
        ("ALACRITTY_WINDOW_ID", "7"),
        ("WEZTERM_PANE", "1"),
        ("VTE_VERSION", "7600"),
        ("TMUX", "/tmp/tmux-501/default,1,0"),
        ("TMUX_PANE", "%0"),
        ("TERM_PROGRAM", "iTerm.app"),
        ("TERM", "xterm-kitty"),
        ("MELTTY_TEST_KEPT", "kept"),
    ];
    for (name, value) in inherited {
        // SAFETY: this is the only test in the binary and no other thread
        // reads the environment while it is changed.
        unsafe { std::env::set_var(name, value) };
    }
    let names: Vec<&str> = inherited.iter().map(|(name, _)| *name).collect();
    let script = format!(
        "for v in {}; do eval \"printf '%s=%s;' $v \\\"\\${{$v-unset}}\\\"\"; done",
        names.join(" ")
    );
    let mut s = sh(&script);
    assert_eq!(s.join_reader(), ReadEnd::Eof);
    assert_eq!(
        s.text(),
        "TERM_SESSION_ID=unset;ITERM_SESSION_ID=unset;ITERM_PROFILE=unset;\
         KITTY_WINDOW_ID=unset;KITTY_PID=unset;ALACRITTY_WINDOW_ID=unset;\
         WEZTERM_PANE=unset;VTE_VERSION=unset;TMUX=unset;TMUX_PANE=unset;\
         TERM_PROGRAM=meltty;TERM=xterm-256color;MELTTY_TEST_KEPT=kept;"
    );
}
