//! SM/RM, DECSET/DECRST, DECRQM, the alternate screen and left/right
//! margins.

mod common;

use common::*;
use meltty_input::{MouseEncoding, MouseProtocol};
use meltty_term::{
    CellFlags, ColorScheme, CursorShape, CursorStyle, TermConfig, TermEvent, TermModes,
};

fn modes(input: &[u8]) -> TermModes {
    term(10, 4, input).modes()
}

// ----- ANSI modes ---------------------------------------------------------------------

#[test]
fn irm_inserts() {
    let t = term(6, 2, b"abcd\x1b[2G\x1b[4hXY");
    assert_eq!(screen_str(&t), "aXYbcd");
    assert!(t.modes().contains(TermModes::INSERT));
    let t = term(6, 2, b"abcd\x1b[2G\x1b[4h\x1b[4lX");
    assert_eq!(screen_str(&t), "aXcd");
}

#[test]
fn irm_pushes_cells_off_the_edge() {
    let t = term(4, 2, b"abcd\x1b[1G\x1b[4hX");
    assert_eq!(screen_str(&t), "Xabc");
}

#[test]
fn lnm_makes_lf_return() {
    let t = term(6, 3, b"\x1b[20hab\ncd");
    assert_eq!(screen_str(&t), "ab|cd");
    let t = term(6, 3, b"\x1b[20h\x1b[20lab\ncd");
    assert_eq!(screen_str(&t), "ab|  cd");
}

#[test]
fn sm_with_several_params() {
    let m = modes(b"\x1b[4;20h");
    assert!(m.contains(TermModes::INSERT | TermModes::LINE_FEED_NEW_LINE));
}

// ----- DEC private modes ---------------------------------------------------------------

#[test]
fn decawm_off_overwrites_last_column() {
    let t = term(4, 2, b"\x1b[?7labcdef");
    assert_eq!(screen_str(&t), "abcf");
    assert_eq!(cursor(&t), (3, 0));
    let t = term(4, 2, b"\x1b[?7labc\x1b[?7hdef");
    assert_eq!(screen_str(&t), "abcd|ef");
}

#[test]
fn decawm_off_drops_wide_char_at_edge() {
    let t = term(4, 2, "\x1b[?7labc漢".as_bytes());
    assert_eq!(screen_str(&t), "abc");
}

#[test]
fn decom_addresses_relative_to_region() {
    let t = term(10, 6, b"\x1b[2;5r\x1b[?6h\x1b[1;1HX\x1b[10;1HY");
    assert_eq!(cell(&t, 0, 1).c, 'X');
    assert_eq!(cell(&t, 0, 4).c, 'Y', "clamped to the bottom margin");
    assert!(t.modes().contains(TermModes::ORIGIN));
}

#[test]
fn decom_homes_cursor() {
    let t = term(10, 6, b"\x1b[3;5r\x1b[5;5H\x1b[?6h");
    assert_eq!(cursor(&t), (0, 2));
    let t = term(10, 6, b"\x1b[3;5r\x1b[?6h\x1b[5;5H\x1b[?6l");
    assert_eq!(cursor(&t), (0, 0));
}

#[test]
fn decom_with_left_right_margins() {
    let t = term(
        10,
        6,
        b"\x1b[?69h\x1b[3;6s\x1b[2;4r\x1b[?6h\x1b[1;1HX\x1b[1;99HY",
    );
    assert_eq!(cell(&t, 2, 1).c, 'X');
    assert_eq!(cell(&t, 5, 1).c, 'Y');
}

#[test]
fn decscnm_reverse_video_forces_redraw() {
    let mut t = new_term(10, 4);
    let epoch = t.damage_epoch();
    t.advance(b"\x1b[?5h");
    assert!(t.modes().contains(TermModes::REVERSE_VIDEO));
    assert_ne!(t.damage_epoch(), epoch);
}

#[test]
fn dectcem() {
    assert!(!term(10, 4, b"\x1b[?25l").cursor().visible);
    assert!(term(10, 4, b"\x1b[?25l\x1b[?25h").cursor().visible);
}

#[test]
fn keyboard_modes() {
    let t = term(10, 4, b"\x1b[?1h\x1b[?66h\x1b[?67h");
    let k = t.keyboard_modes();
    assert!(k.app_cursor && k.app_keypad && k.backarrow_sends_bs);
    let t = term(10, 4, b"\x1b[?1h\x1b[?66h\x1b[?67h\x1b[?1;66;67l");
    let k = t.keyboard_modes();
    assert!(!k.app_cursor && !k.app_keypad && !k.backarrow_sends_bs);
}

#[test]
fn att610_cursor_blink() {
    let (t, events) = feed(10, 4, b"\x1b[?12h");
    assert!(t.cursor().style.blinking);
    assert_eq!(
        events,
        [TermEvent::CursorStyleChanged(t.cursor().style)],
        "one event"
    );
    let (_, events) = feed(10, 4, b"\x1b[?12l");
    assert!(events.is_empty(), "unchanged: no event");
    let (t, events) = feed(10, 4, b"\x1b[?12h\x1b[?12l");
    assert!(!t.cursor().style.blinking);
    assert_eq!(events, [TermEvent::CursorStyleChanged(t.cursor().style)]);
}

fn blinking_block() -> TermConfig {
    TermConfig {
        cursor_style: CursorStyle {
            shape: CursorShape::Block,
            blinking: true,
        },
        ..TermConfig::default()
    }
}

#[test]
fn att610_reset_keeps_a_configured_blink() {
    // terminfo's cnorm for xterm-256color, sent by vim and curses.
    let (t, events) = feed_into(
        || new_term_with(10, 4, blinking_block()),
        b"\x1b[?12l\x1b[?25h",
    );
    assert!(t.cursor().style.blinking);
    assert!(events.is_empty(), "nothing changed: {events:?}");
    let (t, events) = feed_into(
        || new_term_with(10, 4, blinking_block()),
        b"\x1b[?12h\x1b[?12l",
    );
    assert!(t.cursor().style.blinking);
    assert!(events.is_empty(), "set on top of a blink: {events:?}");
}

#[test]
fn att610_reset_keeps_a_decscusr_blink() {
    let t = term(10, 4, b"\x1b[5 q\x1b[?12l");
    assert_eq!(
        t.cursor().style,
        CursorStyle {
            shape: CursorShape::Bar,
            blinking: true
        }
    );
}

#[test]
fn decscusr_overrides_att610() {
    let (t, events) = feed(10, 4, b"\x1b[?12h\x1b[6 q");
    assert_eq!(
        t.cursor().style,
        CursorStyle {
            shape: CursorShape::Bar,
            blinking: false
        }
    );
    assert_eq!(events, [TermEvent::CursorStyleChanged(t.cursor().style)]);
    assert_eq!(decrqm(b"\x1b[?12h\x1b[6 q", "\x1b[?12$p"), "\x1b[?12;2$y");
}

#[test]
fn decrqm_att610_reports_the_mode_not_the_blink() {
    let reply =
        |input: &[u8]| replies(&feed_into(|| new_term_with(10, 4, blinking_block()), input).1);
    assert_eq!(reply(b"\x1b[?12$p"), "\x1b[?12;2$y");
    assert_eq!(reply(b"\x1b[?12h\x1b[?12$p"), "\x1b[?12;1$y");
}

#[test]
fn config_reload_keeps_att610() {
    let mut t = term(10, 4, b"\x1b[?12h");
    t.set_config(TermConfig {
        cursor_style: CursorStyle {
            shape: CursorShape::Bar,
            blinking: false,
        },
        ..TermConfig::default()
    });
    let style = CursorStyle {
        shape: CursorShape::Bar,
        blinking: true,
    };
    assert_eq!(t.cursor().style, style);
    let events: Vec<TermEvent> = t.drain_events().collect();
    assert_eq!(events, [TermEvent::CursorStyleChanged(style)]);
}

#[test]
fn ris_resets_att610() {
    assert!(!term(10, 4, b"\x1b[?12h\x1bc").cursor().style.blinking);
    assert_eq!(decrqm(b"\x1b[?12h\x1bc", "\x1b[?12$p"), "\x1b[?12;2$y");
}

#[test]
fn focus_and_bracketed_paste() {
    assert!(modes(b"\x1b[?1004h").contains(TermModes::FOCUS_REPORTING));
    assert!(modes(b"\x1b[?2004h").contains(TermModes::BRACKETED_PASTE));
    assert!(!modes(b"\x1b[?2004h\x1b[?2004l").contains(TermModes::BRACKETED_PASTE));
}

// ----- mouse ----------------------------------------------------------------------------------

#[test]
fn mouse_protocols() {
    let cases: [(&[u8], MouseProtocol); 4] = [
        (b"\x1b[?9h", MouseProtocol::X10),
        (b"\x1b[?1000h", MouseProtocol::Normal),
        (b"\x1b[?1002h", MouseProtocol::ButtonEvent),
        (b"\x1b[?1003h", MouseProtocol::AnyEvent),
    ];
    for (input, protocol) in cases {
        let (t, events) = feed(10, 4, input);
        assert_eq!(t.mouse_modes().protocol, protocol);
        assert_eq!(events, [TermEvent::MouseModesChanged(t.mouse_modes())]);
    }
}

#[test]
fn mouse_protocol_reset_turns_off() {
    let t = term(10, 4, b"\x1b[?1003h\x1b[?1000l");
    assert_eq!(t.mouse_modes().protocol, MouseProtocol::Off);
}

#[test]
fn mouse_encodings() {
    let cases: [(&[u8], MouseEncoding); 4] = [
        (b"\x1b[?1005h", MouseEncoding::Utf8),
        (b"\x1b[?1006h", MouseEncoding::Sgr),
        (b"\x1b[?1015h", MouseEncoding::Urxvt),
        (b"\x1b[?1016h", MouseEncoding::SgrPixels),
    ];
    for (input, encoding) in cases {
        assert_eq!(term(10, 4, input).mouse_modes().encoding, encoding);
    }
}

#[test]
fn mouse_encoding_reset_only_if_active() {
    let t = term(10, 4, b"\x1b[?1006h\x1b[?1005l");
    assert_eq!(t.mouse_modes().encoding, MouseEncoding::Sgr);
    let t = term(10, 4, b"\x1b[?1006h\x1b[?1006l");
    assert_eq!(t.mouse_modes().encoding, MouseEncoding::Default);
}

#[test]
fn mouse_mode_events_are_coalesced() {
    let (t, events) = feed(10, 4, b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(events, [TermEvent::MouseModesChanged(t.mouse_modes())]);
    let (_, events) = feed(10, 4, b"\x1b[?1000l");
    assert!(events.is_empty(), "no change, no event");
}

#[test]
fn alternate_scroll_mode() {
    assert!(
        term(10, 4, b"").mouse_modes().alternate_scroll,
        "on by default"
    );
    assert!(!term(10, 4, b"\x1b[?1007l").mouse_modes().alternate_scroll);
}

// ----- alternate screen ----------------------------------------------------------------------

#[test]
fn alt_screen_1049_saves_and_restores() {
    let (t, events) = feed(10, 4, b"main\x1b[?1049h\x1b[2;3Halt");
    assert!(t.is_alt_screen());
    assert!(t.modes().contains(TermModes::ALTERNATE_SCREEN));
    assert_eq!(screen_str(&t), "|  alt");
    assert_eq!(events, [TermEvent::AlternateScreen(true)]);

    let (t, events) = feed(10, 4, b"main\x1b[?1049h\x1b[2;3Halt\x1b[?1049l");
    assert!(!t.is_alt_screen());
    assert_eq!(screen_str(&t), "main");
    assert_eq!(cursor(&t), (4, 0));
    // State events of the same kind coalesce into the latest.
    assert_eq!(events, [TermEvent::AlternateScreen(false)]);
}

#[test]
fn alt_screen_1049_clears_on_entry() {
    let t = term(10, 4, b"\x1b[?1049hold\x1b[?1049l\x1b[?1049h");
    assert_eq!(screen_str(&t), "");
}

#[test]
fn alt_screen_47_keeps_content_and_cursor() {
    let t = term(10, 4, b"\x1b[?47hold\x1b[?47l\x1b[?47h");
    assert_eq!(screen_str(&t), "old");
    let t = term(10, 4, b"ab\x1b[?47h\x1b[3;3H\x1b[?47l");
    assert_eq!(cursor(&t), (2, 2), "47 does not restore the cursor");
}

#[test]
fn alt_screen_1047_clears_without_cursor_save() {
    let t = term(10, 4, b"\x1b[?1047hold\x1b[?1047l\x1b[?1047h");
    assert_eq!(screen_str(&t), "");
    let t = term(10, 4, b"ab\x1b[?1047h\x1b[3;3H\x1b[?1047l");
    assert_eq!(cursor(&t), (2, 2));
}

#[test]
fn alt_screen_has_no_scrollback() {
    let t = term(5, 2, b"\x1b[?1049h1\r\n2\r\n3\r\n4");
    assert_eq!(screen(&t), ["3", "4"]);
    assert!(history(&t).is_empty());
    assert_eq!(t.grid().history_len(), 0);
}

#[test]
fn alt_screen_ed2_does_not_feed_history() {
    let t = term(5, 2, b"\x1b[?1049hab\x1b[2J\x1b[?1049l");
    assert!(history(&t).is_empty());
}

#[test]
fn alt_screen_keeps_primary_scrollback() {
    let t = term(5, 2, b"1\r\n2\r\n3\x1b[?1049hx\x1b[?1049l");
    assert_eq!(history(&t), ["1"]);
    assert_eq!(screen(&t), ["2", "3"]);
}

#[test]
fn alt_screen_entry_twice_is_a_no_op() {
    let (t, events) = feed(10, 4, b"\x1b[?1049hx\x1b[?1049h");
    assert_eq!(screen_str(&t), "x");
    assert_eq!(events, [TermEvent::AlternateScreen(true)]);
    let (_, events) = feed(10, 4, b"\x1b[?1049l");
    assert!(events.is_empty());
}

#[test]
fn alt_screen_decsc_is_per_screen() {
    // DECSC on the alternate screen does not clobber the primary's.
    let t = term(
        10,
        4,
        b"\x1b[2;2H\x1b7\x1b[?47h\x1b[4;4H\x1b7\x1b[?47l\x1b[H\x1b8",
    );
    assert_eq!(cursor(&t), (1, 1));
}

#[test]
fn alt_screen_entry_returns_viewport_to_bottom() {
    let mut t = new_term(5, 2);
    t.advance(b"1\r\n2\r\n3\r\n4");
    t.scroll_display(meltty_term::Scroll::Top);
    assert_eq!(t.primary_grid().display_offset(), 2);
    t.advance(b"\x1b[?1049h");
    assert_eq!(t.primary_grid().display_offset(), 0);
    assert_eq!(t.display_offset(), 0);
}

#[test]
fn alt_screen_switch_forces_redraw() {
    let mut t = new_term(5, 2);
    let epoch = t.damage_epoch();
    t.advance(b"\x1b[?1049h");
    assert_ne!(t.damage_epoch(), epoch);
}

#[test]
fn ris_leaves_alt_screen() {
    let (t, events) = feed(10, 4, b"\x1b[?1049h\x1bc");
    assert!(!t.is_alt_screen());
    // State events of the same kind coalesce into the latest.
    assert_eq!(events, [TermEvent::AlternateScreen(false)]);
}

#[test]
fn mode_1048_saves_and_restores_cursor() {
    let t = term(10, 4, b"\x1b[2;3H\x1b[?1048h\x1b[H\x1b[?1048l");
    assert_eq!(cursor(&t), (2, 1));
}

// ----- left/right margins ---------------------------------------------------------------------

#[test]
fn decslrm_requires_declrmm() {
    // Without DECLRMM, CSI s is SCOSC.
    let t = term(10, 4, b"\x1b[2;3H\x1b[s\x1b[H\x1b[ux");
    assert_eq!(cell(&t, 2, 1).c, 'x');
    // With DECLRMM, CSI s sets margins and homes the cursor.
    let t = term(10, 4, b"\x1b[?69h\x1b[3;6s");
    assert_eq!(cursor(&t), (0, 0));
    assert!(t.modes().contains(TermModes::LEFT_RIGHT_MARGINS));
}

#[test]
fn printing_wraps_at_right_margin() {
    let t = term(10, 4, b"\x1b[?69h\x1b[3;6s\x1b[1;3Habcdefg");
    assert_eq!(screen(&t)[0], "  abcd");
    assert_eq!(screen(&t)[1], "  efg");
    assert!(t.grid().screen_row(0).unwrap().is_wrapped());
}

#[test]
fn cr_goes_to_left_margin() {
    let t = term(10, 4, b"\x1b[?69h\x1b[3;6s\x1b[1;5H\rx");
    assert_eq!(cell(&t, 2, 0).c, 'x');
    // Left of the margin, CR goes to column 0.
    let t = term(10, 4, b"\x1b[?69h\x1b[3;6s\x1b[1;2H\rx");
    assert_eq!(cell(&t, 0, 0).c, 'x');
}

#[test]
fn ich_dch_respect_right_margin() {
    let input = b"abcdefghij\x1b[?69h\x1b[3;6s\x1b[1;4H\x1b[2@";
    let t = term(10, 2, input);
    assert_eq!(screen_str(&t), "abc  dghij");
    let input = b"abcdefghij\x1b[?69h\x1b[3;6s\x1b[1;4H\x1b[2P";
    let t = term(10, 2, input);
    assert_eq!(screen_str(&t), "abcf  ghij");
}

#[test]
fn ich_outside_margins_is_ignored() {
    let t = term(10, 2, b"abcdefghij\x1b[?69h\x1b[3;6s\x1b[1;8H\x1b[2@");
    assert_eq!(screen_str(&t), "abcdefghij");
}

#[test]
fn il_dl_respect_left_right_margins() {
    let rows = b"abcdef\r\nghijkl\r\nmnopqr";
    let t = term(
        6,
        3,
        &[&rows[..], b"\x1b[?69h\x1b[2;4s\x1b[1;2H\x1b[L"].concat(),
    );
    assert_eq!(screen(&t), ["a   ef", "gbcdkl", "mhijqr"]);
    let t = term(
        6,
        3,
        &[&rows[..], b"\x1b[?69h\x1b[2;4s\x1b[1;2H\x1b[M"].concat(),
    );
    assert_eq!(screen(&t), ["ahijef", "gnopkl", "m   qr"]);
}

#[test]
fn scroll_up_inside_margins_has_no_history() {
    let rows = b"abcdef\r\nghijkl\r\nmnopqr";
    let t = term(6, 3, &[&rows[..], b"\x1b[?69h\x1b[2;4s\x1b[S"].concat());
    assert_eq!(screen(&t), ["ahijef", "gnopkl", "m   qr"]);
    assert!(history(&t).is_empty());
}

#[test]
fn linefeed_at_bottom_scrolls_only_inside_margins() {
    let rows = b"abcdef\r\nghijkl\r\nmnopqr";
    let t = term(
        6,
        3,
        &[&rows[..], b"\x1b[?69h\x1b[2;4s\x1b[3;3H\n"].concat(),
    );
    assert_eq!(screen(&t), ["ahijef", "gnopkl", "m   qr"]);
    // Outside the margins, LF at the bottom does not scroll.
    let t = term(
        6,
        3,
        &[&rows[..], b"\x1b[?69h\x1b[2;4s\x1b[3;6H\n"].concat(),
    );
    assert_eq!(screen(&t), ["abcdef", "ghijkl", "mnopqr"]);
}

#[test]
fn declrmm_reset_restores_full_width() {
    let t = term(10, 4, b"\x1b[?69h\x1b[3;6s\x1b[?69l\x1b[1;3Habcdefg");
    assert_eq!(screen(&t)[0], "  abcdefg");
}

#[test]
fn decslrm_invalid_is_ignored() {
    let t = term(10, 4, b"\x1b[?69h\x1b[5;5s\x1b[1;3Habcdefg");
    assert_eq!(screen(&t)[0], "  abcdefg");
}

#[test]
fn wide_char_at_right_margin_wraps_without_leading_spacer() {
    let t = term(10, 4, "\x1b[?69h\x1b[1;4s\x1b[1;4H漢".as_bytes());
    assert_eq!(screen(&t)[1], "漢");
    assert!(
        !cell(&t, 3, 0)
            .flags
            .contains(CellFlags::LEADING_WIDE_SPACER)
    );
}

/// A wide character wrapping at the right margin blanks the margin
/// column; a wide character that started there must go whole, not leave
/// its second half (past the margin) as a spacer without a wide cell.
#[test]
fn wide_char_wrapping_at_right_margin_clears_wide_char_under_it() {
    let t = term(
        20,
        3,
        "\x1b[1;9H漢\x1b[?69h\x1b[1;9s\x1b[1;9H字\x1b[1;11HZ".as_bytes(),
    );
    check_invariants(&t);
    assert_eq!(screen(&t)[0], "          Z");
    assert_eq!(screen(&t)[1], "字");
    assert!(!cell(&t, 9, 0).flags.contains(CellFlags::WIDE_SPACER));
}

// ----- synchronized output, grapheme clustering, reports --------------------------------------

#[test]
fn synchronized_output() {
    let mut t = new_term(10, 4);
    assert!(!t.is_synchronized_update());
    t.advance(b"\x1b[?2026h");
    assert!(t.is_synchronized_update());
    assert!(t.modes().contains(TermModes::SYNCHRONIZED_OUTPUT));
    let since = t.synchronized_update_since().expect("in progress");
    t.advance(b"\x1b[?2026h");
    assert_eq!(
        t.synchronized_update_since(),
        Some(since),
        "re-set keeps start"
    );
    t.advance(b"\x1b[?2026l");
    assert!(!t.is_synchronized_update());
    assert_eq!(t.synchronized_update_since(), None);
}

#[test]
fn ris_ends_synchronized_output() {
    let mut t = new_term(10, 4);
    t.advance(b"\x1b[?2026h\x1bc");
    assert!(!t.is_synchronized_update());
}

#[test]
fn grapheme_clustering_mode() {
    assert!(
        modes(b"").contains(TermModes::GRAPHEME_CLUSTERING),
        "on by default"
    );
    // Off: VS16 does not widen, ZWJ sequences split into cells.
    let t = term(10, 2, "\x1b[?2027l❤\u{FE0F}x".as_bytes());
    assert_eq!(cursor(&t), (2, 0));
    let t = term(10, 2, "\x1b[?2027l👨\u{200D}👩".as_bytes());
    assert_eq!(cursor(&t), (4, 0));
    let t = term(10, 2, "👨\u{200D}👩".as_bytes());
    assert_eq!(cursor(&t), (2, 0));
}

#[test]
fn color_scheme_reports() {
    let mut t = new_term(10, 4);
    t.set_color_scheme(ColorScheme::Light);
    assert!(!t.has_events(), "not enabled: no report");
    t.advance(b"\x1b[?2031h");
    t.set_color_scheme(ColorScheme::Light);
    assert!(!t.has_events(), "unchanged: no report");
    t.set_color_scheme(ColorScheme::Dark);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(replies(&events), "\x1b[?997;1n");
    t.set_color_scheme(ColorScheme::Light);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(replies(&events), "\x1b[?997;2n");
    assert_eq!(t.color_scheme(), ColorScheme::Light);
}

#[test]
fn in_band_resize_reports_on_enable() {
    let (_, events) = feed(80, 24, b"\x1b[?2048h");
    assert_eq!(replies(&events), "\x1b[48;24;80;480;800t");
    let (_, events) = feed(80, 24, b"\x1b[?2048h\x1b[?2048h");
    assert_eq!(
        replies(&events),
        "\x1b[48;24;80;480;800t\x1b[48;24;80;480;800t"
    );
}

#[test]
fn in_band_resize_reports_every_resize() {
    let (mut t, _) = feed(80, 24, b"\x1b[?2048h");
    t.resize(size(100, 30));
    let events: Vec<TermEvent> = t.drain_events().collect();
    assert_eq!(replies(&events), "\x1b[48;30;100;600;1000t");
    t.resize(size(100, 30));
    assert_eq!(t.drain_events().count(), 0, "same size: no report");
    t.advance(b"\x1b[?2048l");
    t.resize(size(90, 30));
    let events: Vec<TermEvent> = t.drain_events().collect();
    assert_eq!(replies(&events), "", "reports are off");
}

// ----- DECRQM ---------------------------------------------------------------------------------

fn decrqm(setup: &[u8], query: &str) -> String {
    let input = [setup, query.as_bytes()].concat();
    let (_, events) = feed(10, 4, &input);
    replies(&events)
}

#[test]
fn decrqm_ansi_modes() {
    assert_eq!(decrqm(b"", "\x1b[4$p"), "\x1b[4;2$y");
    assert_eq!(decrqm(b"\x1b[4h", "\x1b[4$p"), "\x1b[4;1$y");
    assert_eq!(decrqm(b"\x1b[20h", "\x1b[20$p"), "\x1b[20;1$y");
    assert_eq!(decrqm(b"", "\x1b[99$p"), "\x1b[99;0$y");
}

#[test]
fn decrqm_dec_modes_default_state() {
    let set = [7, 25, 1007, 2027];
    let reset = [
        1, 5, 6, 9, 12, 47, 66, 67, 69, 1000, 1002, 1003, 1004, 1005, 1006, 1015, 1016, 1047, 1048,
        1049, 2004, 2026, 2031, 2048,
    ];
    for mode in set {
        assert_eq!(
            decrqm(b"", &format!("\x1b[?{mode}$p")),
            format!("\x1b[?{mode};1$y")
        );
    }
    for mode in reset {
        assert_eq!(
            decrqm(b"", &format!("\x1b[?{mode}$p")),
            format!("\x1b[?{mode};2$y"),
            "mode {mode}"
        );
    }
}

#[test]
fn decrqm_dec_modes_after_set() {
    for mode in [
        1, 5, 6, 12, 66, 67, 69, 1000, 1004, 1006, 1049, 2004, 2026, 2031, 2048,
    ] {
        let reply = decrqm(
            format!("\x1b[?{mode}h").as_bytes(),
            &format!("\x1b[?{mode}$p"),
        );
        assert!(
            reply.ends_with(&format!("\x1b[?{mode};1$y")),
            "mode {mode}: {reply:?}"
        );
    }
    for mode in [7, 25, 2027] {
        let reply = decrqm(
            format!("\x1b[?{mode}l").as_bytes(),
            &format!("\x1b[?{mode}$p"),
        );
        assert_eq!(reply, format!("\x1b[?{mode};2$y"));
    }
}

#[test]
fn decrqm_mouse_protocols_are_exclusive() {
    assert_eq!(decrqm(b"\x1b[?1003h", "\x1b[?1000$p"), "\x1b[?1000;2$y");
    assert_eq!(decrqm(b"\x1b[?1003h", "\x1b[?1003$p"), "\x1b[?1003;1$y");
}

#[test]
fn decrqm_unknown_dec_mode() {
    assert_eq!(decrqm(b"", "\x1b[?12345$p"), "\x1b[?12345;0$y");
    assert_eq!(decrqm(b"", "\x1b[?$p"), "\x1b[?0;0$y");
}
