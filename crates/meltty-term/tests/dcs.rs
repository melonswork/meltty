//! Device control strings: DECRQSS and XTGETTCAP.

mod common;

use common::*;

fn reply_to(input: &[u8]) -> String {
    let (_, events) = feed(80, 24, input);
    replies(&events)
}

/// The DECRQSS reply for `setting` after `setup`.
fn decrqss(setup: &str, setting: &str) -> String {
    reply_to(format!("{setup}\x1bP$q{setting}\x1b\\").as_bytes())
}

// ----- DECRQSS ----------------------------------------------------------------------------

#[test]
fn decrqss_sgr_default() {
    assert_eq!(decrqss("", "m"), "\x1bP1$r0m\x1b\\");
}

#[test]
fn decrqss_sgr_attributes() {
    assert_eq!(
        decrqss("\x1b[1;2;3;5;7;8;9;53m", "m"),
        "\x1bP1$r0;1;2;3;5;7;8;9;53m\x1b\\"
    );
}

#[test]
fn decrqss_sgr_underlines() {
    assert_eq!(decrqss("\x1b[4m", "m"), "\x1bP1$r0;4m\x1b\\");
    assert_eq!(decrqss("\x1b[21m", "m"), "\x1bP1$r0;4:2m\x1b\\");
    assert_eq!(decrqss("\x1b[4:3m", "m"), "\x1bP1$r0;4:3m\x1b\\");
    assert_eq!(decrqss("\x1b[4:5m", "m"), "\x1bP1$r0;4:5m\x1b\\");
}

#[test]
fn decrqss_sgr_colors() {
    assert_eq!(decrqss("\x1b[31;42m", "m"), "\x1bP1$r0;31;42m\x1b\\");
    assert_eq!(decrqss("\x1b[91;102m", "m"), "\x1bP1$r0;91;102m\x1b\\");
    assert_eq!(
        decrqss("\x1b[38;5;200;48:2::1:2:3m", "m"),
        "\x1bP1$r0;38;5;200;48;2;1;2;3m\x1b\\"
    );
    assert_eq!(
        decrqss("\x1b[58:2::10:20:30m", "m"),
        "\x1bP1$r0;58:2::10:20:30m\x1b\\"
    );
    assert_eq!(decrqss("\x1b[58;5;9m", "m"), "\x1bP1$r0;58:5:9m\x1b\\");
}

#[test]
fn decrqss_sgr_reply_restores_the_pen() {
    let setup = "\x1b[1;3;4:3;38;2;1;2;3;48;5;17;58:5:4;91m";
    let first = decrqss(setup, "m");
    let value = first
        .strip_prefix("\x1bP1$r")
        .and_then(|r| r.strip_suffix("\x1b\\"))
        .unwrap();
    let second = decrqss(&format!("\x1b[{value}"), "m");
    assert_eq!(first, second);
}

#[test]
fn decrqss_scroll_region() {
    assert_eq!(decrqss("", "r"), "\x1bP1$r1;24r\x1b\\");
    assert_eq!(decrqss("\x1b[5;10r", "r"), "\x1bP1$r5;10r\x1b\\");
}

#[test]
fn decrqss_left_right_margins() {
    assert_eq!(decrqss("", "s"), "\x1bP1$r1;80s\x1b\\");
    assert_eq!(decrqss("\x1b[?69h\x1b[3;40s", "s"), "\x1bP1$r3;40s\x1b\\");
}

#[test]
fn decrqss_cursor_style() {
    assert_eq!(decrqss("", " q"), "\x1bP1$r2 q\x1b\\");
    for n in 1..=6 {
        assert_eq!(
            decrqss(&format!("\x1b[{n} q"), " q"),
            format!("\x1bP1$r{n} q\x1b\\"),
            "DECSCUSR {n}"
        );
    }
}

#[test]
fn decrqss_misc_settings() {
    assert_eq!(decrqss("", "\"p"), "\x1bP1$r65;1\"p\x1b\\");
    assert_eq!(decrqss("", "\"q"), "\x1bP1$r0\"q\x1b\\");
    assert_eq!(decrqss("", "t"), "\x1bP1$r24t\x1b\\");
}

#[test]
fn decrqss_unknown_settings_are_invalid() {
    for setting in ["", "x", "mm", "$}", &"m".repeat(100)] {
        assert_eq!(decrqss("", setting), "\x1bP0$r\x1b\\", "{setting:?}");
    }
}

#[test]
fn decrqss_terminated_by_can_is_not_answered() {
    let (t, events) = feed(80, 24, b"\x1bP$qm\x18ok");
    assert_eq!(replies(&events), "");
    assert_eq!(screen_str(&t), "ok");
}

#[test]
fn other_dcs_are_ignored() {
    let (t, events) = feed(80, 24, b"\x1bP1;2|data\x1b\\\x1bPq#0;2;0;0;0~~\x1b\\ok");
    assert!(events.is_empty());
    assert_eq!(screen_str(&t), "ok");
}
