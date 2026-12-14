//! Operating system commands: titles, colours, working directory,
//! hyperlinks, clipboard, notifications, progress, pointer shapes and
//! iTerm2 extensions.

mod common;

use common::*;
use meltty_term::TermEvent;

/// The events of `input` other than replies.
fn events_of(input: &[u8]) -> Vec<TermEvent> {
    let (_, events) = feed(20, 4, input);
    events
        .into_iter()
        .filter(|e| !matches!(e, TermEvent::PtyWrite(_)))
        .collect()
}

/// The replies to `input`.
fn reply_to(input: &[u8]) -> String {
    let (_, events) = feed(20, 4, input);
    replies(&events)
}

// ----- titles (OSC 0, 1, 2) ----------------------------------------------------------------

#[test]
fn osc_0_sets_title_and_icon_name() {
    let (t, events) = feed(20, 4, b"\x1b]0;hello\x07");
    assert_eq!(t.title(), Some("hello"));
    assert_eq!(t.icon_name(), Some("hello"));
    assert_eq!(events, [TermEvent::TitleChanged(Some("hello".into()))]);
}

#[test]
fn osc_0_with_st_terminator() {
    let t = term(20, 4, b"\x1b]0;hello\x1b\\after");
    assert_eq!(t.title(), Some("hello"));
    assert_eq!(screen_str(&t), "after");
}

#[test]
fn osc_2_sets_only_the_title() {
    let t = term(20, 4, b"\x1b]2;window\x07");
    assert_eq!(t.title(), Some("window"));
    assert_eq!(t.icon_name(), None);
}

#[test]
fn osc_1_sets_only_the_icon_name() {
    let (t, events) = feed(20, 4, b"\x1b]1;icon\x07");
    assert_eq!(t.icon_name(), Some("icon"));
    assert_eq!(t.title(), None);
    assert!(events.is_empty(), "the title did not change");
}

#[test]
fn title_keeps_semicolons() {
    let t = term(20, 4, b"\x1b]2;a;b;c\x07");
    assert_eq!(t.title(), Some("a;b;c"));
}

#[test]
fn title_utf8() {
    let t = term(20, 4, "\x1b]2;zażółć 🦀\x07".as_bytes());
    assert_eq!(t.title(), Some("zażółć 🦀"));
}

#[test]
fn title_invalid_utf8_is_replaced() {
    let t = term(20, 4, b"\x1b]2;a\xffb\x07");
    assert_eq!(t.title(), Some("a\u{FFFD}b"));
}

#[test]
fn title_drops_control_characters() {
    let t = term(20, 4, "\x1b]2;a\tb\u{85}c\x7f\x07".as_bytes());
    assert_eq!(t.title(), Some("abc"));
}

#[test]
fn empty_title_resets_to_default() {
    let (t, events) = feed(20, 4, b"\x1b]2;x\x07\x1b]2;\x07");
    assert_eq!(t.title(), None);
    assert_eq!(events.last(), Some(&TermEvent::TitleChanged(None)));
    let t = term(20, 4, b"\x1b]0;x\x07\x1b]0\x07");
    assert_eq!(t.title(), None, "no text at all");
    assert_eq!(t.icon_name(), None);
}

#[test]
fn unchanged_title_sends_no_event() {
    let events = events_of(b"\x1b]2;x\x07\x1b]0;x\x07");
    assert_eq!(events, [TermEvent::TitleChanged(Some("x".into()))]);
}

#[test]
fn long_titles_are_cut() {
    let mut input = b"\x1b]2;".to_vec();
    input.extend(std::iter::repeat_n(b'x', 10_000));
    input.push(0x07);
    let t = term(20, 4, &input);
    assert_eq!(t.title().map(str::len), Some(4096));
}

#[test]
fn title_stack_restores_osc_titles() {
    let t = term(
        20,
        4,
        b"\x1b]2;first\x07\x1b[22;0t\x1b]2;second\x07\x1b[23;0t",
    );
    assert_eq!(t.title(), Some("first"));
}

#[test]
fn unknown_osc_is_ignored() {
    let (t, events) = feed(20, 4, b"\x1b]5000;x\x07\x1b]abc\x07\x1b];\x07ok");
    assert!(events.is_empty());
    assert_eq!(screen_str(&t), "ok");
    assert_eq!(reply_to(b"\x1b]9999;?\x07"), "");
}
