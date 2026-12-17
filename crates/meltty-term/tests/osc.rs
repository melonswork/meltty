//! Operating system commands: titles, colours, working directory,
//! hyperlinks, clipboard, notifications, progress, pointer shapes and
//! iTerm2 extensions.

mod common;

use std::time::Duration;

use common::*;
use meltty_term::{
    Attention, ClipboardKind, Hyperlink, NamedColor, Notification, NotificationTimeout, NotifyWhen,
    Palette, PointerShape, Progress, ProgressState, Rgb, RowFlags, TermConfig, TermEvent, TermSize,
    Terminal, Terminator, Urgency, WorkingDirectory,
};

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

// ----- dynamic colours (OSC 10–19, 110–119) ----------------------------------------------

#[test]
fn osc_10_11_12_set_default_and_cursor_colours() {
    let (t, events) = feed(
        20,
        4,
        b"\x1b]10;#102030\x07\x1b]11;rgb:40/50/60\x1b\\\x1b]12;#708090\x07",
    );
    let p = t.palette();
    assert_eq!(p.foreground, Rgb::new(0x10, 0x20, 0x30));
    assert_eq!(p.background, Rgb::new(0x40, 0x50, 0x60));
    assert_eq!(p.cursor, Some(Rgb::new(0x70, 0x80, 0x90)));
    assert_eq!(events, [TermEvent::ColorsChanged]);
}

#[test]
fn osc_10_queries() {
    let t = new_term(20, 4);
    let p = t.palette();
    let expected = format!(
        "\x1b]10;{}\x07\x1b]11;{}\x07\x1b]12;{}\x07",
        p.foreground.to_x11_spec(),
        p.background.to_x11_spec(),
        p.foreground.to_x11_spec(),
    );
    assert_eq!(
        reply_to(b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07"),
        expected,
        "an unset cursor colour reports the foreground"
    );
}

#[test]
fn osc_11_query_with_st() {
    let reply = reply_to(b"\x1b]11;#000000\x07\x1b]11;?\x1b\\");
    assert_eq!(reply, "\x1b]11;rgb:0000/0000/0000\x1b\\");
}

#[test]
fn osc_10_multiple_values_continue_with_the_next_colour() {
    let (t, _) = feed(20, 4, b"\x1b]10;#010101;#020202;#030303\x07");
    let p = t.palette();
    assert_eq!(p.foreground, Rgb::new(1, 1, 1));
    assert_eq!(p.background, Rgb::new(2, 2, 2));
    assert_eq!(p.cursor, Some(Rgb::new(3, 3, 3)));
    let reply = reply_to(b"\x1b]10;#010101;?\x07");
    let bg = Palette::default().background.to_x11_spec();
    assert_eq!(reply, format!("\x1b]11;{bg}\x07"));
}

#[test]
fn osc_17_19_selection_colours() {
    let (t, _) = feed(20, 4, b"\x1b]17;#112233\x07\x1b]19;#445566\x07");
    assert_eq!(
        t.palette().selection_background,
        Some(Rgb::new(0x11, 0x22, 0x33))
    );
    assert_eq!(
        t.palette().selection_foreground,
        Some(Rgb::new(0x44, 0x55, 0x66))
    );
    let reply = reply_to(b"\x1b]17;#112233\x07\x1b]17;?\x07");
    assert_eq!(reply, "\x1b]17;rgb:1111/2222/3333\x07");
}

#[test]
fn unsupported_dynamic_colours_are_ignored() {
    let (t, events) = feed(20, 4, b"\x1b]13;#ffffff\x07\x1b]14;?\x07\x1b]18;?\x07");
    assert!(events.is_empty());
    assert_eq!(*t.palette(), Palette::default());
}

#[test]
fn colour_oscs_accept_x11_names() {
    let (t, events) = feed(
        20,
        4,
        b"\x1b]4;1;red;2;SteelBlue4\x07\x1b]10;white\x07\x1b]11;black\x07\x1b]12;dark orange\x07",
    );
    let p = t.palette();
    assert_eq!(p.color(1), Rgb::new(255, 0, 0));
    assert_eq!(p.color(2), Rgb::new(54, 100, 139));
    assert_eq!(p.foreground, Rgb::new(255, 255, 255));
    assert_eq!(p.background, Rgb::new(0, 0, 0));
    assert_eq!(p.cursor, Some(Rgb::new(255, 140, 0)));
    assert_eq!(events, [TermEvent::ColorsChanged]);
    assert_eq!(
        reply_to(b"\x1b]11;gray\x07\x1b]11;?\x07"),
        "\x1b]11;rgb:bebe/bebe/bebe\x07",
        "X11's gray, not CSS's"
    );
}

#[test]
fn osc_11_bad_spec_is_ignored() {
    let (t, events) = feed(20, 4, b"\x1b]11;notacolour\x07\x1b]11;\x07");
    assert!(events.is_empty());
    assert_eq!(*t.palette(), Palette::default());
}

#[test]
fn osc_110_111_112_reset() {
    let set = b"\x1b]10;#010101\x07\x1b]11;#020202\x07\x1b]12;#030303\x07";
    let input = [&set[..], b"\x1b]110\x07\x1b]111\x07\x1b]112\x07"].concat();
    let (t, events) = feed(20, 4, &input);
    assert_eq!(*t.palette(), Palette::default());
    assert_eq!(events, [TermEvent::ColorsChanged]);
}

#[test]
fn osc_117_119_reset_selection_colours() {
    let input = b"\x1b]17;#010101\x07\x1b]19;#020202\x07\x1b]117\x07\x1b]119\x07";
    let t = term(20, 4, input);
    assert_eq!(*t.palette(), Palette::default());
}

#[test]
fn osc_reset_uses_the_configured_colours() {
    let mut config = TermConfig::default();
    config.palette.background = Rgb::new(9, 9, 9);
    config.palette.cursor = Some(Rgb::new(8, 8, 8));
    let make = || new_term_with(20, 4, config.clone());
    let input = b"\x1b]11;#ffffff\x07\x1b]12;#ffffff\x07\x1b]111\x07\x1b]112\x07";
    let (t, _) = feed_into(make, input);
    assert_eq!(t.palette().background, Rgb::new(9, 9, 9));
    assert_eq!(t.palette().cursor, Some(Rgb::new(8, 8, 8)));
}

#[test]
fn reset_without_change_sends_no_event() {
    assert!(events_of(b"\x1b]110\x07\x1b]112\x07\x1b]119\x07").is_empty());
}

#[test]
fn ris_restores_the_configured_colours() {
    let make = || {
        let mut t = new_term(20, 4);
        t.advance(b"\x1b]11;#ffffff\x07\x1b]4;1;#000000\x07");
        t.drain_events().for_each(drop);
        t
    };
    let (t, events) = feed_into(make, b"\x1bc");
    assert_eq!(*t.palette(), Palette::default());
    assert_eq!(events, [TermEvent::ColorsChanged]);
}

#[test]
fn ris_without_colour_changes_sends_no_colour_event() {
    assert!(events_of(b"\x1bc").is_empty());
}

// ----- working directory (OSC 7) ----------------------------------------------------------

fn cwd(host: Option<&str>, path: &str) -> WorkingDirectory {
    WorkingDirectory {
        host: host.map(str::to_owned),
        path: path.into(),
    }
}

#[test]
fn osc_7_reports_the_working_directory() {
    let (t, events) = feed(20, 4, b"\x1b]7;file://myhost/home/me/src\x07");
    let expected = cwd(Some("myhost"), "/home/me/src");
    assert_eq!(t.working_directory(), Some(&expected));
    assert_eq!(events, [TermEvent::CwdChanged(expected)]);
}

#[test]
fn osc_7_percent_decodes_the_path() {
    let t = term(20, 4, b"\x1b]7;file:///tmp/a%20dir/za%C5%BC\x1b\\");
    assert_eq!(t.working_directory(), Some(&cwd(None, "/tmp/a dir/zaż")));
}

#[test]
fn osc_7_only_reports_changes() {
    let mut t = new_term(20, 4);
    t.advance(b"\x1b]7;file:///a\x07");
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(events, [TermEvent::CwdChanged(cwd(None, "/a"))]);
    t.advance(b"\x1b]7;file:///a\x07");
    assert!(!t.has_events(), "unchanged");
    // Consecutive changes coalesce into the latest.
    let events = events_of(b"\x1b]7;file:///a\x07\x1b]7;file:///b\x07");
    assert_eq!(events, [TermEvent::CwdChanged(cwd(None, "/b"))]);
}

#[test]
fn osc_7_rejects_garbage() {
    for bad in [
        &b"\x1b]7;\x07"[..],
        b"\x1b]7;/tmp\x07",
        b"\x1b]7;https://example.com/x\x07",
        b"\x1b]7;file://host\x07",
        b"\x1b]7;file:///%ff\x07",
    ] {
        let (t, events) = feed(20, 4, bad);
        assert_eq!(t.working_directory(), None, "{bad:?}");
        assert!(events.is_empty());
    }
}

#[test]
fn osc_7_survives_reset() {
    let t = term(20, 4, b"\x1b]7;file:///a\x07\x1bc");
    assert_eq!(t.working_directory(), Some(&cwd(None, "/a")));
}

// ----- hyperlinks (OSC 8) -----------------------------------------------------------------

/// The URI of the link on screen cell `(col, row)`.
fn link_at(t: &Terminal, col: usize, row: usize) -> Option<Hyperlink> {
    let id = cell(t, col, row).hyperlink()?;
    t.hyperlink(id).cloned()
}

fn link(uri: &str, id: Option<&str>) -> Hyperlink {
    Hyperlink {
        uri: uri.into(),
        id: id.map(Into::into),
    }
}

#[test]
fn osc_8_links_the_printed_text() {
    let t = term(
        20,
        4,
        b"a\x1b]8;;http://example.com\x1b\\link\x1b]8;;\x1b\\b",
    );
    assert_eq!(link_at(&t, 0, 0), None);
    for col in 1..5 {
        assert_eq!(link_at(&t, col, 0), Some(link("http://example.com", None)));
    }
    assert_eq!(link_at(&t, 5, 0), None);
    assert_eq!(screen_str(&t), "alinkb");
}

#[test]
fn osc_8_with_bel_terminator() {
    let t = term(20, 4, b"\x1b]8;;file:///etc\x07x\x1b]8;;\x07y");
    assert_eq!(link_at(&t, 0, 0), Some(link("file:///etc", None)));
    assert_eq!(link_at(&t, 1, 0), None);
}

#[test]
fn osc_8_id_joins_pieces() {
    let t = term(
        20,
        4,
        b"\x1b]8;id=1;http://a\x1b\\ab\x1b]8;;\x1b\\ \x1b]8;id=1;http://a\x1b\\cd\x1b]8;;\x1b\\",
    );
    let first = cell(&t, 0, 0).hyperlink();
    assert!(first.is_some());
    assert_eq!(cell(&t, 3, 0).hyperlink(), first);
    assert_eq!(link_at(&t, 3, 0), Some(link("http://a", Some("1"))));
}

#[test]
fn osc_8_without_id_is_never_joined() {
    let t = term(
        20,
        4,
        b"\x1b]8;;http://a\x1b\\a\x1b]8;;http://a\x1b\\b\x1b]8;;\x1b\\",
    );
    assert_ne!(cell(&t, 0, 0).hyperlink(), cell(&t, 1, 0).hyperlink());
    assert_eq!(link_at(&t, 1, 0), Some(link("http://a", None)));
}

#[test]
fn osc_8_different_ids_or_uris_differ() {
    let t = term(
        20,
        4,
        b"\x1b]8;id=1;http://a\x1b\\a\x1b]8;id=2;http://a\x1b\\b\x1b]8;id=1;http://b\x1b\\c",
    );
    let ids: Vec<_> = (0..3).map(|x| cell(&t, x, 0).hyperlink()).collect();
    assert_ne!(ids[0], ids[1]);
    assert_ne!(ids[0], ids[2]);
}

#[test]
fn osc_8_new_link_replaces_the_open_one() {
    let t = term(20, 4, b"\x1b]8;;http://a\x1b\\a\x1b]8;;http://b\x1b\\b");
    assert_eq!(link_at(&t, 1, 0), Some(link("http://b", None)));
}

#[test]
fn osc_8_ignores_other_params() {
    let t = term(20, 4, b"\x1b]8;x=y:id=z:w;http://a\x1b\\a");
    assert_eq!(link_at(&t, 0, 0), Some(link("http://a", Some("z"))));
}

#[test]
fn osc_8_uri_may_contain_semicolons() {
    let t = term(20, 4, b"\x1b]8;;http://a/?x=1;y=2\x1b\\a");
    assert_eq!(link_at(&t, 0, 0), Some(link("http://a/?x=1;y=2", None)));
}

#[test]
fn osc_8_survives_sgr_reset_and_keeps_colours() {
    let t = term(
        20,
        4,
        b"\x1b]8;;http://a\x1b\\\x1b[31ma\x1b[0mb\x1b[4:3;58:5:2mc",
    );
    assert_eq!(link_at(&t, 1, 0), Some(link("http://a", None)));
    let c = cell(&t, 2, 0);
    assert_eq!(c.underline_color(), Some(meltty_term::Color::Indexed(2)));
    assert_eq!(link_at(&t, 2, 0), Some(link("http://a", None)));
    assert_eq!(
        cell(&t, 0, 0).fg,
        meltty_term::Color::Named(NamedColor::Red)
    );
}

#[test]
fn osc_8_link_on_wide_characters_and_wraps() {
    let t = term(
        4,
        4,
        "\x1b]8;;http://a\x1b\\漢字abc\x1b]8;;\x1b\\".as_bytes(),
    );
    assert_eq!(link_at(&t, 0, 0), Some(link("http://a", None)));
    assert_eq!(link_at(&t, 2, 0), Some(link("http://a", None)));
    assert_eq!(link_at(&t, 2, 1), Some(link("http://a", None)));
    assert_eq!(link_at(&t, 3, 1), None);
}

#[test]
fn osc_8_overlong_or_malformed_links_are_plain_text() {
    let mut input = b"\x1b]8;;http://a\x1b\\a\x1b]8;;".to_vec();
    input.extend(std::iter::repeat_n(b'x', 9000));
    input.extend_from_slice(b"\x1b\\b");
    let t = term(20, 4, &input);
    assert_eq!(link_at(&t, 1, 0), None, "overlong URI closes the link");
    let t = term(20, 4, b"\x1b]8;http://a\x1b\\a\x1b]8;;\x01\x1b\\b");
    assert_eq!(link_at(&t, 0, 0), None, "no parameter section");
    assert_eq!(link_at(&t, 1, 0), None);
}

#[test]
fn erased_cells_lose_their_link() {
    let t = term(20, 4, b"\x1b]8;;http://a\x1b\\abc\x1b[1;2H\x1b[K");
    assert_eq!(link_at(&t, 0, 0), Some(link("http://a", None)));
    assert_eq!(link_at(&t, 1, 0), None);
}

#[test]
fn reset_drops_links() {
    let t = term(20, 4, b"\x1b]8;;http://a\x1b\\a\x1bcb");
    assert_eq!(link_at(&t, 0, 0), None);
}

// ----- clipboard (OSC 52) -----------------------------------------------------------------

fn store(clipboard: ClipboardKind, text: &str) -> TermEvent {
    TermEvent::ClipboardStore {
        clipboard,
        text: text.into(),
    }
}

#[test]
fn osc_52_stores_decoded_text() {
    let events = events_of(b"\x1b]52;c;aGVsbG8gd29ybGQ=\x07");
    assert_eq!(events, [store(ClipboardKind::Clipboard, "hello world")]);
}

#[test]
fn osc_52_targets() {
    let events = events_of(b"\x1b]52;p;eA==\x1b\\\x1b]52;s;eQ==\x1b\\");
    assert_eq!(
        events,
        [
            store(ClipboardKind::Primary, "x"),
            store(ClipboardKind::Selection, "y"),
        ],
        "requests are not coalesced"
    );
    let events = events_of(b"\x1b]52;;eA==\x07");
    assert_eq!(events, [store(ClipboardKind::Clipboard, "x")], "empty Pc");
    let events = events_of(b"\x1b]52;cpc;eA==\x07");
    assert_eq!(
        events,
        [
            store(ClipboardKind::Clipboard, "x"),
            store(ClipboardKind::Primary, "x"),
        ]
    );
    assert!(events_of(b"\x1b]52;0q;eA==\x07").is_empty(), "cut buffers");
}

#[test]
fn osc_52_utf8_and_unpadded() {
    let text = "zażółć 🦀";
    let mut input = b"\x1b]52;c;".to_vec();
    let encoded = base64_of(text.as_bytes());
    input.extend_from_slice(encoded.trim_end_matches('=').as_bytes());
    input.push(0x07);
    assert_eq!(events_of(&input), [store(ClipboardKind::Clipboard, text)]);
}

#[test]
fn osc_52_invalid_utf8_is_replaced() {
    let events = events_of(b"\x1b]52;c;/w==\x07");
    assert_eq!(events, [store(ClipboardKind::Clipboard, "\u{FFFD}")]);
}

#[test]
fn osc_52_empty_data_clears() {
    let events = events_of(b"\x1b]52;c;\x07");
    assert_eq!(events, [store(ClipboardKind::Clipboard, "")]);
}

#[test]
fn osc_52_invalid_base64_is_ignored() {
    assert!(events_of(b"\x1b]52;c;!!!\x07").is_empty());
    assert!(events_of(b"\x1b]52;c\x07").is_empty(), "no data section");
}

#[test]
fn osc_52_query_requests_a_load() {
    let events = events_of(b"\x1b]52;c;?\x07");
    let [TermEvent::ClipboardLoad(request)] = &events[..] else {
        panic!("expected a load request, got {events:?}");
    };
    assert_eq!(request.clipboard, ClipboardKind::Clipboard);
    assert_eq!(request.terminator, Terminator::Bel);
    assert_eq!(request.response("hi"), b"\x1b]52;c;aGk=\x07");
}

#[test]
fn osc_52_query_with_st_answers_with_st() {
    let events = events_of(b"\x1b]52;ps;?\x1b\\");
    let [TermEvent::ClipboardLoad(request)] = &events[..] else {
        panic!("expected a load request, got {events:?}");
    };
    assert_eq!(request.clipboard, ClipboardKind::Primary);
    assert_eq!(request.response(""), b"\x1b]52;p;\x1b\\");
}

/// Standard base64 with padding, for building test input.
fn base64_of(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(A[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ----- progress (OSC 9;4) -----------------------------------------------------------------

fn progress(state: ProgressState, percent: Option<u8>) -> Option<Progress> {
    Some(Progress { state, percent })
}

#[test]
fn osc_9_4_normal_progress() {
    let (t, events) = feed(20, 4, b"\x1b]9;4;1;42\x07");
    assert_eq!(t.progress(), progress(ProgressState::Normal, Some(42)));
    assert_eq!(
        events,
        [TermEvent::ProgressChanged(progress(
            ProgressState::Normal,
            Some(42)
        ))]
    );
}

#[test]
fn osc_9_4_states() {
    let cases: [(&[u8], Option<Progress>); 7] = [
        (b"\x1b]9;4;1\x07", progress(ProgressState::Normal, Some(0))),
        (
            b"\x1b]9;4;1;250\x07",
            progress(ProgressState::Normal, Some(100)),
        ),
        (
            b"\x1b]9;4;2;10\x07",
            progress(ProgressState::Error, Some(10)),
        ),
        (b"\x1b]9;4;2\x07", progress(ProgressState::Error, None)),
        (
            b"\x1b]9;4;3;50\x07",
            progress(ProgressState::Indeterminate, None),
        ),
        (
            b"\x1b]9;4;4;70\x1b\\",
            progress(ProgressState::Paused, Some(70)),
        ),
        (b"\x1b]9;4;1;5\x07\x1b]9;4;0\x07", None),
    ];
    for (input, expected) in cases {
        assert_eq!(term(20, 4, input).progress(), expected, "{input:?}");
    }
}

#[test]
fn osc_9_4_error_and_pause_keep_the_percentage() {
    let t = term(20, 4, b"\x1b]9;4;1;30\x07\x1b]9;4;2\x07");
    assert_eq!(t.progress(), progress(ProgressState::Error, Some(30)));
    let t = term(20, 4, b"\x1b]9;4;1;30\x07\x1b]9;4;4;\x07");
    assert_eq!(t.progress(), progress(ProgressState::Paused, Some(30)));
}

#[test]
fn osc_9_4_remove_forms() {
    for input in [&b"\x1b]9;4;0;0\x07"[..], b"\x1b]9;4\x07", b"\x1b]9;4;\x07"] {
        let mut t = term(20, 4, b"\x1b]9;4;1;1\x07");
        t.drain_events().for_each(drop);
        t.advance(input);
        assert_eq!(t.progress(), None, "{input:?}");
        let events: Vec<_> = t.drain_events().collect();
        assert_eq!(events, [TermEvent::ProgressChanged(None)]);
    }
}

#[test]
fn osc_9_4_ignores_unknown_states_and_repeats() {
    let t = term(20, 4, b"\x1b]9;4;1;9\x07\x1b]9;4;5;1\x07\x1b]9;4;x\x07");
    assert_eq!(t.progress(), progress(ProgressState::Normal, Some(9)));
    let mut t = term(20, 4, b"\x1b]9;4;1;9\x07");
    t.drain_events().for_each(drop);
    t.advance(b"\x1b]9;4;1;9\x07");
    assert!(!t.has_events(), "unchanged");
}

#[test]
fn the_owner_can_clear_the_progress() {
    let mut t = term(20, 4, b"\x1b]9;4;1;60\x07");
    t.drain_events().for_each(drop);
    t.clear_progress();
    assert_eq!(t.progress(), None);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(events, [TermEvent::ProgressChanged(None)]);
    t.clear_progress();
    assert!(!t.has_events(), "nothing to clear");
}

#[test]
fn printing_after_progress_is_told_apart() {
    // A program that reported progress and exited, then the prompt.
    let mut t = term(20, 4, b"$ prog\r\n\x1b]9;4;1;55\x07");
    assert!(!t.printed_since_progress(), "nothing after it yet");
    t.advance(b"$ ");
    assert!(t.printed_since_progress(), "the prompt came after it");
    // A new report starts again from where the cursor is.
    t.advance(b"\x1b]9;4;1;60\x07");
    assert!(!t.printed_since_progress());
    // A line feed is printing too.
    t.advance(b"\r\n");
    assert!(t.printed_since_progress());
    // Without progress, nothing to tell.
    t.advance(b"\x1b]9;4;0\x07x");
    assert!(!t.printed_since_progress());
}

#[test]
fn reset_removes_progress() {
    let mut t = term(20, 4, b"\x1b]9;4;3\x07");
    t.drain_events().for_each(drop);
    t.advance(b"\x1bc");
    assert_eq!(t.progress(), None);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(events, [TermEvent::ProgressChanged(None)]);
}

#[test]
fn osc_9_9_reports_the_working_directory() {
    let t = term(20, 4, b"\x1b]9;9;\"/home/me\"\x07");
    assert_eq!(t.working_directory(), Some(&cwd(None, "/home/me")));
    let t = term(20, 4, b"\x1b]9;9;/tmp\x07");
    assert_eq!(t.working_directory(), Some(&cwd(None, "/tmp")));
    let t = term(20, 4, b"\x1b]9;9;C:\\Users\x07");
    assert_eq!(t.working_directory(), None);
}

#[test]
fn other_conemu_commands_are_ignored() {
    for input in [
        &b"\x1b]9;1;100\x07"[..],
        b"\x1b]9;2;hi\x07",
        b"\x1b]9;12\x07",
    ] {
        let (t, events) = feed(20, 4, input);
        assert!(events.is_empty(), "{input:?}");
        assert_eq!(t.progress(), None);
    }
}

// ----- tab colours (OSC 6, OSC 1337 SetColors=tab) ----------------------------------------

#[test]
fn osc_6_sets_the_tab_colour_one_component_at_a_time() {
    let (t, events) = feed(
        20,
        4,
        b"\x1b]6;1;bg;red;brightness;255\x07\x1b]6;1;bg;green;brightness;128\x1b\\\
          \x1b]6;1;bg;blue;brightness;7\x07",
    );
    assert_eq!(t.tab_color(), Some(Rgb::new(255, 128, 7)));
    assert_eq!(
        events,
        [TermEvent::TabColorChanged(Some(Rgb::new(255, 128, 7)))],
        "coalesced"
    );
    let t = term(20, 4, b"\x1b]6;1;bg;green;brightness;200\x07");
    assert_eq!(
        t.tab_color(),
        Some(Rgb::new(0, 200, 0)),
        "others start black"
    );
}

#[test]
fn osc_6_default_removes_the_tab_colour() {
    let mut t = term(20, 4, b"\x1b]6;1;bg;red;brightness;9\x07");
    t.drain_events().for_each(drop);
    t.advance(b"\x1b]6;1;bg;*;default\x07");
    assert_eq!(t.tab_color(), None);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(events, [TermEvent::TabColorChanged(None)]);
    t.advance(b"\x1b]6;1;bg;*;default\x07");
    assert!(!t.has_events(), "unchanged");
}

#[test]
fn osc_6_clamps_and_ignores_malformed_sequences() {
    let t = term(20, 4, b"\x1b]6;1;bg;blue;brightness;999\x07");
    assert_eq!(t.tab_color(), Some(Rgb::new(0, 0, 255)));
    for input in [
        &b"\x1b]6;1;bg;red;brightness;-1\x07"[..],
        b"\x1b]6;1;bg;pink;brightness;10\x07",
        b"\x1b]6;1;bg;red;darkness;10\x07",
        b"\x1b]6;1;bg;red;brightness\x07",
        b"\x1b]6;1;bg;red;brightness;1;2\x07",
        b"\x1b]6;1;fg;red;brightness;10\x07",
        b"\x1b]6;2;bg;red;brightness;10\x07",
        b"\x1b]6;1;1\x07",
        b"\x1b]6\x07",
        b"\x1b]6;1;bg;red;brightness;99999999999999\x07",
    ] {
        let (t, events) = feed(20, 4, input);
        assert_eq!(t.tab_color(), None, "{input:?}");
        assert!(events.is_empty(), "{input:?}");
    }
}

#[test]
fn osc_1337_set_colors_tab() {
    let cases: [(&[u8], Option<Rgb>); 7] = [
        (
            b"\x1b]1337;SetColors=tab=ff8000\x07",
            Some(Rgb::new(255, 128, 0)),
        ),
        (
            b"\x1b]1337;SetColors=tab=F80\x07",
            Some(Rgb::new(255, 136, 0)),
        ),
        (
            b"\x1b]1337;SetColors=tab=srgb:102030\x07",
            Some(Rgb::new(16, 32, 48)),
        ),
        (
            b"\x1b]1337;SetColors=tab=p3:fff\x07",
            Some(Rgb::new(255, 255, 255)),
        ),
        (
            b"\x1b]1337;SetColors=tab=i:1\x07",
            Some(Palette::default().color(1)),
        ),
        (b"\x1b]1337;SetColors=tab=xyz\x07", None),
        (b"\x1b]1337;SetColors=fg=ff0000\x07", None),
    ];
    for (input, expected) in cases {
        assert_eq!(term(20, 4, input).tab_color(), expected, "{input:?}");
    }
    for bad in [
        &b"tab=12345"[..],
        b"tab=hsl:fff",
        b"tab=i:256",
        b"tab=i:",
        b"tab=",
        b"tab=\xff\xfe\xfd",
        b"tab=+1+2+3",
    ] {
        let mut input = b"\x1b]1337;SetColors=".to_vec();
        input.extend_from_slice(bad);
        input.push(0x07);
        assert_eq!(term(20, 4, &input).tab_color(), None, "{bad:?}");
    }
}

#[test]
fn osc_1337_set_colors_tab_default_removes_it() {
    let t = term(
        20,
        4,
        b"\x1b]1337;SetColors=tab=123456\x07\x1b]1337;SetColors=tab=default\x07",
    );
    assert_eq!(t.tab_color(), None);
}

#[test]
fn reset_keeps_the_tab_colour() {
    let t = term(20, 4, b"\x1b]1337;SetColors=tab=00ff00\x07\x1bc");
    assert_eq!(t.tab_color(), Some(Rgb::new(0, 255, 0)));
}

// ----- notifications (OSC 9, 777) ---------------------------------------------------------

fn notifications(input: &[u8]) -> Vec<Notification> {
    events_of(input)
        .into_iter()
        .filter_map(|e| match e {
            TermEvent::Notification(n) => Some(n),
            _ => None,
        })
        .collect()
}

fn texts(n: &[Notification]) -> Vec<(&str, &str)> {
    n.iter()
        .map(|n| (n.title.as_str(), n.body.as_str()))
        .collect()
}

#[test]
fn osc_9_text_notifies() {
    let n = notifications(b"\x1b]9;Build finished\x07");
    assert_eq!(texts(&n), [("Build finished", "")]);
    let n = &n[0];
    assert_eq!(n.id, None);
    assert_eq!(n.urgency, Urgency::Normal);
    assert_eq!(n.when, NotifyWhen::Always);
    assert!(n.focus_on_click);
    assert!(!n.report_click && !n.report_close);
    assert_eq!(n.activation_response(None), None);
}

#[test]
fn osc_9_text_with_semicolons_and_utf8() {
    let n = notifications("\x1b]9;a;b ✓\x1b\\".as_bytes());
    assert_eq!(texts(&n), [("a;b ✓", "")]);
    let n = notifications(b"\x1b]9;42;x\x07");
    assert_eq!(texts(&n), [("42;x", "")], "not a ConEmu command");
}

#[test]
fn osc_9_empty_text_is_ignored() {
    assert!(notifications(b"\x1b]9;\x07").is_empty());
    assert!(notifications(b"\x1b]9\x07").is_empty());
}

#[test]
fn osc_9_strips_controls_and_caps_length() {
    let n = notifications(b"\x1b]9;a\tb\x07");
    assert_eq!(texts(&n), [("ab", "")]);
    let mut input = b"\x1b]9;".to_vec();
    input.extend(std::iter::repeat_n(b'x', 10_000));
    input.push(0x07);
    assert_eq!(notifications(&input)[0].title.len(), 4096);
}

#[test]
fn consecutive_notifications_are_all_kept() {
    let n = notifications(b"\x1b]9;one\x07\x1b]9;two\x07");
    assert_eq!(texts(&n), [("one", ""), ("two", "")]);
}

#[test]
fn osc_777_notify() {
    let n = notifications(b"\x1b]777;notify;Title;Body; with semicolon\x07");
    assert_eq!(texts(&n), [("Title", "Body; with semicolon")]);
    let n = notifications(b"\x1b]777;notify;;only body\x1b\\");
    assert_eq!(texts(&n), [("only body", "")]);
    let n = notifications(b"\x1b]777;notify;only title\x07");
    assert_eq!(texts(&n), [("only title", "")]);
}

#[test]
fn osc_777_other_commands_are_ignored() {
    assert!(notifications(b"\x1b]777;precmd\x07").is_empty());
    assert!(notifications(b"\x1b]777;notify;;\x07").is_empty());
    assert!(notifications(b"\x1b]777\x07").is_empty());
}

// ----- kitty notifications (OSC 99) -------------------------------------------------------

#[test]
fn osc_99_simple_title() {
    let n = notifications(b"\x1b]99;;Hello world\x1b\\");
    assert_eq!(texts(&n), [("Hello world", "")]);
    assert_eq!(n[0].id, None);
    assert!(n[0].focus_on_click);
}

#[test]
fn osc_99_chunks_join_by_id() {
    let input = b"\x1b]99;i=1:d=0;Hello \x1b\\\x1b]99;i=1:d=0;world\x1b\\\x1b]99;i=1:p=body;This is cool\x1b\\";
    let n = notifications(input);
    assert_eq!(texts(&n), [("Hello world", "This is cool")]);
    assert_eq!(n[0].id.as_deref(), Some("1"));
}

#[test]
fn osc_99_incomplete_chunks_wait() {
    assert!(notifications(b"\x1b]99;i=1:d=0;Hello\x1b\\").is_empty());
    let n = notifications(b"\x1b]99;i=a:d=0;A\x1b\\\x1b]99;i=b;B\x1b\\\x1b]99;i=a;A2\x1b\\");
    assert_eq!(texts(&n), [("B", ""), ("AA2", "")], "interleaved ids");
}

#[test]
fn osc_99_body_only_becomes_the_title() {
    let n = notifications(b"\x1b]99;p=body;just a body\x1b\\");
    assert_eq!(texts(&n), [("just a body", "")]);
    assert!(
        notifications(b"\x1b]99;p=body;\x1b\\").is_empty(),
        "no text"
    );
}

#[test]
fn osc_99_base64_payloads() {
    let title = base64_of("Zażółć".as_bytes());
    let body = base64_of(b"line;with;semicolons");
    let input = format!("\x1b]99;i=x:d=0:e=1;{title}\x1b\\\x1b]99;i=x:e=1:p=body;{body}\x1b\\");
    let n = notifications(input.as_bytes());
    assert_eq!(texts(&n), [("Zażółć", "line;with;semicolons")]);
}

#[test]
fn osc_99_base64_split_after_encoding() {
    let encoded = base64_of(b"Hello world!");
    let (a, b) = encoded.split_at(5);
    let input = format!("\x1b]99;i=s:d=0:e=1;{a}\x1b\\\x1b]99;i=s:e=1;{b}\x1b\\");
    assert_eq!(
        texts(&notifications(input.as_bytes())),
        [("Hello world!", "")]
    );
}

#[test]
fn osc_99_metadata() {
    let app = base64_of(b"myapp");
    let icon = base64_of(b"error");
    let sound = base64_of(b"silent");
    let kind = base64_of(b"build");
    let input = format!(
        "\x1b]99;i=n1:u=2:o=invisible:w=2500:f={app}:n={icon}:n={app}:s={sound}:t={kind}:g=cache-1;T\x1b\\"
    );
    let n = notifications(input.as_bytes());
    let n = &n[0];
    assert_eq!(n.urgency, Urgency::Critical);
    assert_eq!(n.when, NotifyWhen::Invisible);
    assert_eq!(
        n.timeout,
        NotificationTimeout::After(Duration::from_millis(2500))
    );
    assert_eq!(n.app_name.as_deref(), Some("myapp"));
    assert_eq!(n.icon_names, ["error", "myapp"]);
    assert_eq!(n.sound.as_deref(), Some("silent"));
    assert_eq!(n.types, ["build"]);
    assert_eq!(n.icon_cache_id.as_deref(), Some("cache-1"));
    let n = notifications(b"\x1b]99;w=0;T\x1b\\");
    assert_eq!(n[0].timeout, NotificationTimeout::Never);
    let n = notifications(b"\x1b]99;w=-1:u=0;T\x1b\\");
    assert_eq!(n[0].timeout, NotificationTimeout::System);
    assert_eq!(n[0].urgency, Urgency::Low);
}

#[test]
fn osc_99_actions_and_replies() {
    let n = notifications(b"\x1b]99;i=job:a=report,-focus:c=1;Done\x07");
    let n = &n[0];
    assert!(n.report_click && n.report_close && !n.focus_on_click);
    assert_eq!(n.activation_response(None).unwrap(), b"\x1b]99;i=job;\x07");
    assert_eq!(
        n.activation_response(Some(1)).unwrap(),
        b"\x1b]99;i=job;1\x07"
    );
    assert_eq!(n.close_response().unwrap(), b"\x1b]99;i=job:p=close;\x07");
    let n = notifications(b"\x1b]99;a=report;No id\x1b\\");
    assert_eq!(
        n[0].activation_response(None).unwrap(),
        b"\x1b]99;i=0;\x1b\\"
    );
    assert_eq!(n[0].close_response(), None, "c=1 not given");
}

#[test]
fn osc_99_id_is_sanitized_before_echoing() {
    let n = notifications(b"\x1b]99;i=a b%c/\xc5\xbc:a=report;T\x07");
    assert_eq!(n[0].id.as_deref(), Some("abc"));
}

#[test]
fn osc_99_buttons() {
    let input =
        "\x1b]99;i=b:d=0:a=report;Pick\x1b\\\x1b]99;i=b:p=buttons;Yes\u{2028}No\u{2028}\x1b\\";
    let n = notifications(input.as_bytes());
    assert_eq!(n[0].buttons, ["Yes", "No"]);
    let encoded = base64_of("A\u{2028}B".as_bytes());
    let input = format!("\x1b]99;i=c:d=0;T\x1b\\\x1b]99;i=c:p=buttons:e=1;{encoded}\x1b\\");
    assert_eq!(notifications(input.as_bytes())[0].buttons, ["A", "B"]);
}

#[test]
fn osc_99_icon_data_is_dropped() {
    let input = b"\x1b]99;i=i:d=0:p=icon:e=1;iVBORw0KGgo=\x1b\\\x1b]99;i=i;Title\x1b\\";
    assert_eq!(texts(&notifications(input)), [("Title", "")]);
}

#[test]
fn osc_99_close() {
    let events = events_of(b"\x1b]99;i=x:p=close;\x1b\\");
    assert_eq!(events, [TermEvent::CloseNotification("x".into())]);
    assert!(events_of(b"\x1b]99;p=close;\x1b\\").is_empty(), "no id");
    let events =
        events_of(b"\x1b]99;i=y:d=0;Pending\x1b\\\x1b]99;i=y:p=close;\x1b\\\x1b]99;i=y;New\x1b\\");
    let n: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            TermEvent::Notification(n) => Some(n.title.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(n, ["New"], "closing drops the pending chunks");
}

#[test]
fn osc_99_query_replies_with_capabilities() {
    let reply = reply_to(b"\x1b]99;i=q:p=?;\x1b\\");
    assert!(reply.starts_with("\x1b]99;i=q:p=?;"), "{reply:?}");
    assert!(reply.ends_with("\x1b\\"));
    for key in [
        "a=focus,report",
        "c=1",
        "p=title,body,?,close,alive,buttons",
        "u=0,1,2",
        "w=1",
    ] {
        assert!(reply.contains(key), "{key} missing from {reply:?}");
    }
    let reply = reply_to(b"\x1b]99;p=?;\x07");
    assert!(
        reply.starts_with("\x1b]99;p=?;") && reply.ends_with('\x07'),
        "{reply:?}"
    );
    assert!(notifications(b"\x1b]99;p=?;\x07").is_empty());
}

#[test]
fn osc_99_alive_query() {
    let events = events_of(b"\x1b]99;i=me:p=alive;\x1b\\");
    let [TermEvent::NotificationQuery(q)] = &events[..] else {
        panic!("expected a query, got {events:?}");
    };
    assert_eq!(q.id.as_deref(), Some("me"));
    assert_eq!(
        q.response(&["a", "b;c"]),
        b"\x1b]99;i=me:p=alive;a,bc\x1b\\"
    );
    assert_eq!(q.response(&[]), b"\x1b]99;i=me:p=alive;\x1b\\");
}

#[test]
fn osc_99_garbage_is_ignored() {
    for input in [
        &b"\x1b]99\x1b\\"[..],
        b"\x1b]99;\x1b\\",
        b"\x1b]99;p=unknown;x\x1b\\",
        b"\x1b]99;e=1;!!!\x1b\\",
        b"\x1b]99;;\x01\x02\x1b\\",
    ] {
        assert!(notifications(input).is_empty(), "{input:?}");
    }
}

#[test]
fn osc_99_pending_notifications_are_bounded() {
    let mut t = new_term(20, 4);
    for i in 0..1000 {
        t.advance(format!("\x1b]99;i={i}:d=0;{}\x1b\\", "x".repeat(5000)).as_bytes());
    }
    assert!(!t.has_events());
    // The oldest were dropped: finishing one of them starts it afresh.
    t.advance(b"\x1b]99;i=0;fresh\x1b\\\x1b]99;i=999;!\x1b\\");
    let events: Vec<_> = t.drain_events().collect();
    let [TermEvent::Notification(a), TermEvent::Notification(b)] = &events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(a.title, "fresh");
    assert_eq!(b.title.len(), 4096, "text capped");
}

// ----- pointer shapes (OSC 22) ------------------------------------------------------------

#[test]
fn osc_22_sets_the_pointer_shape() {
    let (t, events) = feed(20, 4, b"\x1b]22;pointer\x1b\\");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Pointer));
    assert_eq!(
        events,
        [TermEvent::PointerShapeChanged(Some(PointerShape::Pointer))]
    );
    let t = term(20, 4, b"\x1b]22;=crosshair\x07");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Crosshair));
}

#[test]
fn osc_22_accepts_x11_names() {
    let t = term(20, 4, b"\x1b]22;hand2\x07");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Pointer));
}

#[test]
fn osc_22_set_replaces_the_top_and_empty_resets() {
    let t = term(20, 4, b"\x1b]22;>wait\x07\x1b]22;text\x07\x1b]22;<\x07");
    assert_eq!(t.pointer_shape(), None, "set replaced the pushed shape");
    let (t, events) = feed(20, 4, b"\x1b]22;>wait,help\x07\x1b]22;\x07");
    assert_eq!(t.pointer_shape(), None);
    assert_eq!(events.last(), Some(&TermEvent::PointerShapeChanged(None)));
}

#[test]
fn osc_22_push_and_pop() {
    let mut t = term(20, 4, b"\x1b]22;>wait,help\x07");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Help));
    t.advance(b"\x1b]22;<\x07");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Wait));
    t.advance(b"\x1b]22;<\x07\x1b]22;<\x07");
    assert_eq!(
        t.pointer_shape(),
        None,
        "popping an empty stack is harmless"
    );
}

#[test]
fn osc_22_stack_is_bounded() {
    let mut t = new_term(20, 4);
    for _ in 0..100 {
        t.advance(b"\x1b]22;>wait,help\x07");
    }
    for _ in 0..15 {
        t.advance(b"\x1b]22;<\x07");
    }
    assert_eq!(t.pointer_shape(), Some(PointerShape::Wait));
    t.advance(b"\x1b]22;<\x07");
    assert_eq!(t.pointer_shape(), None);
}

#[test]
fn osc_22_unknown_names_are_ignored() {
    let (t, events) = feed(20, 4, b"\x1b]22;bogus\x07\x1b]22;>nope,wait\x07");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Wait));
    assert_eq!(
        events,
        [TermEvent::PointerShapeChanged(Some(PointerShape::Wait))]
    );
}

#[test]
fn osc_22_queries() {
    assert_eq!(
        reply_to(b"\x1b]22;?pointer,crosshair,no-such-name,wait\x1b\\"),
        "\x1b]22;1,1,0,1\x1b\\"
    );
    assert_eq!(reply_to(b"\x1b]22;?__current__\x07"), "\x1b]22;0\x07");
    assert_eq!(
        reply_to(b"\x1b]22;>wait\x07\x1b]22;?__current__,__default__,__grabbed__\x07"),
        "\x1b]22;wait,text,default\x07"
    );
}

#[test]
fn osc_22_query_answers_at_most_64_names() {
    // A megabyte of empty names must not turn into a megabyte reply.
    let mut input = b"\x1b]22;?wait".to_vec();
    input.extend(std::iter::repeat_n(b',', 1 << 20));
    input.extend_from_slice(b"\x07");
    let mut t = new_term(20, 4);
    t.advance(&input);
    let events: Vec<TermEvent> = t.drain_events().collect();
    let expected = format!("\x1b]22;1{}\x07", ",0".repeat(63));
    assert_eq!(replies(&events), expected);
}

#[test]
fn osc_22_stacks_are_per_screen() {
    let mut t = term(20, 4, b"\x1b]22;wait\x07");
    t.drain_events().for_each(drop);
    t.advance(b"\x1b[?1049h");
    assert_eq!(t.pointer_shape(), None);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(events.last(), Some(&TermEvent::PointerShapeChanged(None)));
    t.advance(b"\x1b]22;pointer\x07");
    t.advance(b"\x1b[?1049l");
    assert_eq!(t.pointer_shape(), Some(PointerShape::Wait));
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(
        events.last(),
        Some(&TermEvent::PointerShapeChanged(Some(PointerShape::Wait)))
    );
    t.advance(b"\x1b[?1049h");
    assert_eq!(t.pointer_shape(), None, "the alternate stack starts empty");
}

#[test]
fn reset_clears_pointer_shapes() {
    let mut t = term(20, 4, b"\x1b]22;wait\x07");
    t.drain_events().for_each(drop);
    t.advance(b"\x1bc");
    assert_eq!(t.pointer_shape(), None);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(events, [TermEvent::PointerShapeChanged(None)]);
}

// ----- iTerm2 (OSC 1337) ------------------------------------------------------------------

#[test]
fn osc_1337_set_user_var() {
    let input = format!("\x1b]1337;SetUserVar=gitBranch={}\x07", base64_of(b"main"));
    let (t, events) = feed(20, 4, input.as_bytes());
    assert_eq!(
        events,
        [TermEvent::UserVarChanged {
            name: "gitBranch".into(),
            value: "main".into()
        }]
    );
    assert_eq!(t.user_var("gitBranch"), Some("main"));
    assert_eq!(t.user_var("other"), None);
}

#[test]
fn osc_1337_user_var_unchanged_is_quiet_and_empty_is_allowed() {
    let set = format!("\x1b]1337;SetUserVar=v={}\x07", base64_of(b"x"));
    let input = format!("{set}{set}\x1b]1337;SetUserVar=v=\x07");
    let (t, events) = feed(20, 4, input.as_bytes());
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(t.user_var("v"), Some(""));
    assert_eq!(t.user_vars().collect::<Vec<_>>(), [("v", "")]);
}

#[test]
fn osc_1337_bad_user_vars_are_ignored() {
    for input in [
        &b"\x1b]1337;SetUserVar=noequals\x07"[..],
        b"\x1b]1337;SetUserVar==eA==\x07",
        b"\x1b]1337;SetUserVar=v=!!!\x07",
        b"\x1b]1337;SetUserVar=a\xffb=eA==\x07",
    ] {
        let (t, events) = feed(20, 4, input);
        assert!(events.is_empty(), "{input:?}");
        assert_eq!(t.user_vars().count(), 0);
    }
}

#[test]
fn osc_1337_user_vars_are_bounded() {
    let mut t = new_term(20, 4);
    for i in 0..1000 {
        t.advance(format!("\x1b]1337;SetUserVar=v{i}=eA==\x07").as_bytes());
    }
    assert_eq!(t.user_vars().count(), 256);
}

#[test]
fn osc_1337_current_dir_and_remote_host() {
    let t = term(20, 4, b"\x1b]1337;CurrentDir=/tmp/x\x07");
    assert_eq!(t.working_directory(), Some(&cwd(None, "/tmp/x")));
    let t = term(
        20,
        4,
        b"\x1b]1337;RemoteHost=me@box\x07\x1b]1337;CurrentDir=/home/me\x07",
    );
    assert_eq!(t.working_directory(), Some(&cwd(Some("box"), "/home/me")));
    let t = term(20, 4, b"\x1b]1337;CurrentDir=relative\x07");
    assert_eq!(t.working_directory(), None);
}

#[test]
fn osc_1337_clear_scrollback() {
    let t = term(10, 2, b"1\r\n2\r\n3\r\n4\x1b]1337;ClearScrollback\x07");
    assert!(history(&t).is_empty());
    assert_eq!(screen_str(&t), "3|4");
}

#[test]
fn osc_1337_set_mark() {
    let t = term(10, 4, b"a\r\nb\x1b]1337;SetMark\x07");
    let flags: Vec<_> = t.grid().screen().map(|(_, r)| r.flags()).collect();
    assert_eq!(flags[0], RowFlags::empty());
    assert_eq!(flags[1], RowFlags::MARK);
}

#[test]
fn set_mark_marks_the_cursor_row() {
    let mut t = term(10, 4, b"a\r\nb\r\nc");
    t.set_mark();
    let flags: Vec<_> = t.grid().screen().map(|(_, r)| r.flags()).collect();
    assert_eq!(
        flags[..3],
        [RowFlags::empty(), RowFlags::empty(), RowFlags::MARK]
    );
}

#[test]
fn osc_1337_focus_and_attention() {
    assert_eq!(
        events_of(b"\x1b]1337;StealFocus\x07"),
        [TermEvent::StealFocus]
    );
    for (value, attention) in [
        ("yes", Attention::Continuous),
        ("once", Attention::Once),
        ("no", Attention::Cancel),
        ("fireworks", Attention::Fireworks),
    ] {
        let input = format!("\x1b]1337;RequestAttention={value}\x07");
        assert_eq!(
            events_of(input.as_bytes()),
            [TermEvent::RequestAttention(attention)]
        );
    }
    assert!(events_of(b"\x1b]1337;RequestAttention=bogus\x07").is_empty());
    let events = events_of(b"\x1b]1337;RequestAttention=yes\x07\x1b]1337;RequestAttention=no\x07");
    assert_eq!(
        events,
        [TermEvent::RequestAttention(Attention::Cancel)],
        "the latest request wins"
    );
}

#[test]
fn osc_1337_copy() {
    let input = format!("\x1b]1337;Copy=:{}\x07", base64_of(b"copied"));
    assert_eq!(
        events_of(input.as_bytes()),
        [store(ClipboardKind::Clipboard, "copied")]
    );
}

#[test]
fn osc_1337_report_cell_size() {
    let mut t = Terminal::new(
        TermSize {
            cols: 20,
            rows: 4,
            cell_width: 9,
            cell_height: 18,
        },
        TermConfig::default(),
    );
    t.advance(b"\x1b]1337;ReportCellSize\x1b\\");
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(
        replies(&events),
        "\x1b]1337;ReportCellSize=18.0;9.0;1.0\x1b\\"
    );
    let mut t = Terminal::new(TermSize::new(20, 4), TermConfig::default());
    t.advance(b"\x1b]1337;ReportCellSize\x07");
    assert!(!t.has_events(), "size unknown");
}

#[test]
fn osc_1337_files_are_accepted_and_dropped() {
    let (t, events) = feed(
        20,
        4,
        b"\x1b]1337;File=name=eC5wbmc=;inline=1:iVBORw0KGgo=\x07\
          \x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart=iVBO\x07\x1b]1337;FileEnd\x07ok",
    );
    assert!(events.is_empty());
    assert_eq!(screen_str(&t), "ok");
}

#[test]
fn osc_1337_unknown_is_ignored() {
    let (t, events) = feed(
        20,
        4,
        b"\x1b]1337;Unknown=1\x07\x1b]1337;\x07\x1b]1337\x07ok",
    );
    assert!(events.is_empty());
    assert_eq!(screen_str(&t), "ok");
}
