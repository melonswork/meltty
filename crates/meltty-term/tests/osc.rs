//! Operating system commands: titles, colours, working directory,
//! hyperlinks, clipboard, notifications, progress, pointer shapes and
//! iTerm2 extensions.

mod common;

use common::*;
use meltty_term::{Palette, Rgb, TermConfig, TermEvent};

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

// ----- palette (OSC 4, 104) ----------------------------------------------------------------

#[test]
fn osc_4_sets_palette_entries() {
    let (t, events) = feed(20, 4, b"\x1b]4;1;rgb:ff/00/00;200;#00ff00\x07");
    assert_eq!(t.palette().color(1), Rgb::new(255, 0, 0));
    assert_eq!(t.palette().color(200), Rgb::new(0, 255, 0));
    assert_eq!(events, [TermEvent::ColorsChanged]);
}

#[test]
fn osc_4_query_replies_with_the_same_terminator() {
    let input = b"\x1b]4;1;rgb:12/34/56\x07";
    let (mut t, _) = feed(20, 4, input);
    t.advance(b"\x1b]4;1;?\x07");
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(replies(&events), "\x1b]4;1;rgb:1212/3434/5656\x07");
    t.advance(b"\x1b]4;1;?\x1b\\");
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(replies(&events), "\x1b]4;1;rgb:1212/3434/5656\x1b\\");
}

#[test]
fn osc_4_query_of_default_entries() {
    let t = new_term(20, 4);
    let expected = format!(
        "\x1b]4;0;{}\x1b\\\x1b]4;255;{}\x1b\\",
        t.palette().color(0).to_x11_spec(),
        t.palette().color(255).to_x11_spec()
    );
    assert_eq!(reply_to(b"\x1b]4;0;?;255;?\x1b\\"), expected);
}

#[test]
fn osc_4_mixed_set_and_query() {
    let reply = reply_to(b"\x1b]4;3;#010203;3;?\x07");
    assert_eq!(reply, "\x1b]4;3;rgb:0101/0202/0303\x07");
}

#[test]
fn osc_4_skips_malformed_pairs() {
    let (t, events) = feed(
        20,
        4,
        b"\x1b]4;256;#ffffff;x;#ffffff;2;nonsense;5;#ffffff;7\x07",
    );
    assert_eq!(t.palette().color(5), Rgb::new(255, 255, 255));
    assert_eq!(*t.palette(), {
        let mut p = Palette::default();
        p.colors[5] = Rgb::new(255, 255, 255);
        p
    });
    assert_eq!(events, [TermEvent::ColorsChanged]);
}

#[test]
fn osc_4_without_change_sends_no_event() {
    let p = Palette::default();
    let input = format!("\x1b]4;1;{}\x07", p.color(1).to_x11_spec());
    assert!(events_of(input.as_bytes()).is_empty());
}

#[test]
fn osc_4_damages_everything() {
    let mut t = term(20, 4, b"x");
    let epoch = t.damage_epoch();
    t.advance(b"\x1b]4;1;#000000\x07");
    assert_ne!(t.damage_epoch(), epoch);
}

#[test]
fn osc_104_resets_entries() {
    let t = term(
        20,
        4,
        b"\x1b]4;1;#000001;2;#000002;3;#000003\x07\x1b]104;1;3\x07",
    );
    let p = Palette::default();
    assert_eq!(t.palette().color(1), p.color(1));
    assert_eq!(t.palette().color(2), Rgb::new(0, 0, 2));
    assert_eq!(t.palette().color(3), p.color(3));
}

#[test]
fn osc_104_without_list_resets_all() {
    let (t, events) = feed(20, 4, b"\x1b]4;1;#000001;255;#000002\x07\x1b]104\x07");
    assert_eq!(*t.palette(), Palette::default());
    assert_eq!(events, [TermEvent::ColorsChanged]);
    let t = term(20, 4, b"\x1b]4;9;#000001\x07\x1b]104;\x07");
    assert_eq!(*t.palette(), Palette::default(), "trailing semicolon");
}

#[test]
fn osc_104_resets_to_the_configured_palette() {
    let mut config = TermConfig::default();
    config.palette.colors[1] = Rgb::new(1, 2, 3);
    let make = || new_term_with(20, 4, config.clone());
    let (t, _) = feed_into(make, b"\x1b]4;1;#ffffff\x07\x1b]104;1\x07");
    assert_eq!(t.palette().color(1), Rgb::new(1, 2, 3));
}
