//! Printing, C0 controls, ESC sequences, cursor movement, editing and
//! scrolling.

mod common;

use common::*;
use meltty_term::{CellFlags, RowFlags, TermEvent};

/// Three rows `abcde`, `fghij`, `klmno` in a 5×3 terminal.
const ABC: &[u8] = b"abcde\r\nfghij\r\nklmno";

/// Rows `a`, `b`, `c`, `d` in a 5×4 terminal.
const ROWS4: &[u8] = b"a\r\nb\r\nc\r\nd";

// ----- printing ------------------------------------------------------------------

#[test]
fn print_text() {
    let t = term(10, 3, b"hello");
    assert_eq!(screen_str(&t), "hello");
    assert_eq!(cursor(&t), (5, 0));
}

#[test]
fn print_utf8_text() {
    let t = term(10, 3, "zażółć".as_bytes());
    assert_eq!(screen_str(&t), "zażółć");
    assert_eq!(cursor(&t), (6, 0));
}

#[test]
fn last_column_sets_pending_wrap() {
    let t = term(5, 3, b"abcde");
    assert_eq!(cursor(&t), (4, 0));
    assert!(t.cursor().pending_wrap);
    assert!(!t.grid().screen_row(0).unwrap().is_wrapped());
}

#[test]
fn autowrap_marks_soft_wrapped_row() {
    let t = term(5, 3, b"abcdefg");
    assert_eq!(screen_str(&t), "abcde|fg");
    assert!(t.grid().screen_row(0).unwrap().is_wrapped());
    assert!(!t.grid().screen_row(1).unwrap().is_wrapped());
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn pending_wrap_cleared_by_cr() {
    let t = term(5, 3, b"abcde\rX");
    assert_eq!(screen_str(&t), "Xbcde");
    assert!(!t.grid().screen_row(0).unwrap().is_wrapped());
}

#[test]
fn pending_wrap_cleared_by_lf_keeps_column() {
    let t = term(5, 3, b"abcde\nX");
    assert_eq!(screen_str(&t), "abcde|    X");
}

#[test]
fn pending_wrap_cleared_by_cursor_movement() {
    let t = term(5, 3, b"abcde\x1b[DX");
    assert_eq!(screen_str(&t), "abcXe");
    let t = term(5, 3, b"abcde\x1b[CX");
    assert_eq!(screen_str(&t), "abcdX");
}

#[test]
fn wrap_at_bottom_scrolls() {
    let t = term(3, 2, b"abcdefgh");
    assert_eq!(screen_str(&t), "def|gh");
    assert_eq!(history(&t), ["abc"]);
}

#[test]
fn wide_chars() {
    let t = term(10, 3, "漢字x".as_bytes());
    assert_eq!(screen_str(&t), "漢字x");
    assert_eq!(cursor(&t), (5, 0));
    assert!(cell(&t, 0, 0).flags.contains(CellFlags::WIDE));
    assert!(cell(&t, 1, 0).flags.contains(CellFlags::WIDE_SPACER));
    assert!(cell(&t, 2, 0).flags.contains(CellFlags::WIDE));
    assert_eq!(cell(&t, 4, 0).c, 'x');
}

#[test]
fn wide_char_exactly_fits_last_columns() {
    let t = term(5, 3, "abc漢".as_bytes());
    assert_eq!(screen_str(&t), "abc漢");
    assert_eq!(cursor(&t), (4, 0));
    assert!(t.cursor().pending_wrap);
}

#[test]
fn wide_char_at_last_column_wraps_first() {
    let t = term(5, 3, "abcd漢".as_bytes());
    assert_eq!(screen_str(&t), "abcd|漢");
    assert!(
        cell(&t, 4, 0)
            .flags
            .contains(CellFlags::LEADING_WIDE_SPACER)
    );
    assert!(t.grid().screen_row(0).unwrap().is_wrapped());
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn overwriting_half_of_a_wide_char_clears_the_other_half() {
    let t = term(10, 3, "漢字\x1b[1Ga".as_bytes());
    assert_eq!(screen_str(&t), "a 字");
    assert!(!cell(&t, 1, 0).flags.contains(CellFlags::WIDE_SPACER));
    let t = term(10, 3, "漢字\x1b[4Gb".as_bytes());
    assert_eq!(screen_str(&t), "漢 b");
    assert!(!cell(&t, 2, 0).flags.contains(CellFlags::WIDE));
}

#[test]
fn wide_over_narrow_and_wide() {
    let t = term(10, 3, "abc\x1b[2G漢".as_bytes());
    assert_eq!(screen_str(&t), "a漢");
    let t = term(10, 3, "漢字\x1b[2G漢".as_bytes());
    assert_eq!(screen_str(&t), " 漢");
    assert!(!cell(&t, 3, 0).flags.contains(CellFlags::WIDE_SPACER));
}

#[test]
fn combining_mark_joins_previous_cell() {
    let t = term(10, 3, "e\u{301}x".as_bytes());
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), "\u{301}");
    assert_eq!(cell(&t, 1, 0).c, 'x');
    assert_eq!(cursor(&t), (2, 0));
    assert_eq!(screen_str(&t), "e\u{301}x");
}

#[test]
fn combining_mark_after_wide_char() {
    let t = term(10, 3, "漢\u{301}".as_bytes());
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), "\u{301}");
    assert_eq!(cursor(&t), (2, 0));
}

#[test]
fn combining_mark_at_pending_wrap() {
    let t = term(3, 3, "abc\u{301}".as_bytes());
    assert_eq!(cell(&t, 2, 0).grapheme_tail(), "\u{301}");
    assert_eq!(cursor(&t), (2, 0));
    assert!(t.cursor().pending_wrap);
}

#[test]
fn zero_width_without_previous_cell_is_dropped() {
    let t = term(10, 3, "\u{301}a".as_bytes());
    assert_eq!(screen_str(&t), "a");
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), "");
}

#[test]
fn zwj_sequence_is_one_wide_cluster() {
    let family = "👨\u{200D}👩\u{200D}👧";
    let t = term(10, 3, format!("{family}x").as_bytes());
    assert_eq!(cell(&t, 0, 0).c, '👨');
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), "\u{200D}👩\u{200D}👧");
    assert!(cell(&t, 0, 0).flags.contains(CellFlags::WIDE));
    assert_eq!(cell(&t, 2, 0).c, 'x');
    assert_eq!(cursor(&t), (3, 0));
}

#[test]
fn emoji_modifier_joins() {
    let t = term(10, 3, "👍🏽x".as_bytes());
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), "🏽");
    assert_eq!(cell(&t, 2, 0).c, 'x');
}

#[test]
fn vs16_widens_narrow_emoji() {
    let t = term(10, 3, "❤\u{FE0F}x".as_bytes());
    assert!(cell(&t, 0, 0).flags.contains(CellFlags::WIDE));
    assert!(cell(&t, 1, 0).flags.contains(CellFlags::WIDE_SPACER));
    assert_eq!(cell(&t, 2, 0).c, 'x');
    assert_eq!(cursor(&t), (3, 0));
}

#[test]
fn vs16_on_non_emoji_does_not_widen() {
    let t = term(10, 3, "a\u{FE0F}x".as_bytes());
    assert!(!cell(&t, 0, 0).flags.contains(CellFlags::WIDE));
    assert_eq!(cell(&t, 1, 0).c, 'x');
}

#[test]
fn vs16_at_right_edge_moves_cluster_to_next_line() {
    let t = term(3, 3, "ab❤\u{FE0F}".as_bytes());
    assert_eq!(screen_str(&t), "ab|❤\u{FE0F}");
    assert!(
        cell(&t, 2, 0)
            .flags
            .contains(CellFlags::LEADING_WIDE_SPACER)
    );
    assert!(cell(&t, 0, 1).flags.contains(CellFlags::WIDE));
    assert!(t.grid().screen_row(0).unwrap().is_wrapped());
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn vs16_widening_overwrites_next_cell() {
    let t = term(10, 3, "❤x\x1b[1G❤\u{FE0F}".as_bytes());
    assert_eq!(screen_str(&t), "❤\u{FE0F}");
    assert_eq!(cursor(&t), (2, 0));
}

#[test]
fn vs15_narrows_wide_emoji() {
    let t = term(10, 3, "⌚\u{FE0E}x".as_bytes());
    assert!(!cell(&t, 0, 0).flags.contains(CellFlags::WIDE));
    assert_eq!(cell(&t, 1, 0).c, 'x');
    assert_eq!(cursor(&t), (2, 0));
}

#[test]
fn regional_indicator_pair_is_one_wide_cluster() {
    let t = term(10, 3, "🇵🇱x".as_bytes());
    assert_eq!(cell(&t, 0, 0).c, '🇵');
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), "🇱");
    assert!(cell(&t, 0, 0).flags.contains(CellFlags::WIDE));
    assert_eq!(cell(&t, 2, 0).c, 'x');
}

#[test]
fn kitty_unicode_placeholder_is_a_char_with_diacritics() {
    let t = term(
        10,
        3,
        "\u{10EEEE}\u{305}\u{30D}\u{10EEEE}\u{305}".as_bytes(),
    );
    assert_eq!(cell(&t, 0, 0).c, '\u{10EEEE}');
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), "\u{305}\u{30D}");
    assert_eq!(cell(&t, 1, 0).c, '\u{10EEEE}');
    assert_eq!(cursor(&t), (2, 0));
}

#[test]
fn grapheme_tail_is_capped() {
    let zalgo: String = std::iter::once('a')
        .chain(std::iter::repeat_n('\u{301}', 1000))
        .collect();
    let t = term(10, 3, zalgo.as_bytes());
    assert!(cell(&t, 0, 0).grapheme_tail().len() <= meltty_term::MAX_GRAPHEME_TAIL);
    assert_eq!(cursor(&t), (1, 0));
}

#[test]
fn c1_code_points_are_dropped() {
    let t = term(10, 3, "a\u{9b}b".as_bytes());
    assert_eq!(screen_str(&t), "ab");
}

#[test]
fn invalid_utf8_prints_replacement() {
    let t = term(10, 3, b"a\xffb");
    assert_eq!(screen_str(&t), "a\u{FFFD}b");
}

#[test]
fn dec_special_graphics() {
    let t = term(10, 3, b"\x1b(0lqkx\x1b(Bq");
    assert_eq!(screen_str(&t), "┌─┐│q");
}

#[test]
fn other_charsets_map_to_ascii() {
    let t = term(10, 3, b"\x1b(A#\x1b(<q");
    assert_eq!(screen_str(&t), "#q");
}

#[test]
fn shift_out_and_in() {
    let t = term(10, 3, b"\x1b)0\x0eqx\x0fq");
    assert_eq!(screen_str(&t), "─│q");
}

#[test]
fn single_shift_affects_one_char() {
    let t = term(10, 3, b"\x1b*0\x1bNqq");
    assert_eq!(screen_str(&t), "─q");
}

#[test]
fn rep_repeats_last_char() {
    assert_eq!(screen_str(&term(10, 3, b"a\x1b[3b")), "aaaa");
    assert_eq!(screen_str(&term(10, 3, b"a\x1b[b")), "aa");
    assert_eq!(screen_str(&term(10, 3, "漢\x1b[2b".as_bytes())), "漢漢漢");
}

#[test]
fn rep_wraps() {
    let t = term(3, 3, b"a\x1b[4b");
    assert_eq!(screen_str(&t), "aaa|aa");
}

#[test]
fn rep_without_previous_char_does_nothing() {
    assert_eq!(screen_str(&term(10, 3, b"\x1b[3b")), "");
}

#[test]
fn rep_huge_count() {
    let t = term(10, 3, b"a\x1b[65535b");
    // 65536 characters: 6553 full rows and 6 more.
    assert_eq!(screen_str(&t), "aaaaaaaaaa|aaaaaaaaaa|aaaaaa");
    assert_eq!(history(&t).len(), 6551);
}

#[test]
fn rep_of_non_ascii_and_in_insert_mode() {
    assert_eq!(screen_str(&term(5, 3, "é\x1b[6b".as_bytes())), "ééééé|éé");
    assert_eq!(screen_str(&term(5, 3, "x漢\x1b[2b".as_bytes())), "x漢漢|漢");
    assert_eq!(
        screen_str(&term(5, 3, "\x1b[?7lé\x1b[65535b".as_bytes())),
        "ééééé"
    );
    assert_eq!(
        screen_str(&term(8, 3, "abc\r\x1b[4h\u{e9}\x1b[2b".as_bytes())),
        "éééabc"
    );
    // Regional indicators pair up into flags.
    let t = term(10, 3, "\u{1F1F5}\x1b[4b".as_bytes());
    assert_eq!(
        screen_str(&t),
        "\u{1F1F5}\u{1F1F5}\u{1F1F5}\u{1F1F5}\u{1F1F5}"
    );
    assert_eq!(cursor(&t), (6, 0));
}

/// REP writes whole runs of a row at once for any character, so floods
/// of `c CSI 65535 b` cost about what ASCII ones do per cell (non-ASCII,
/// insert mode and regional indicators took 5 to 40 times longer,
/// holding the terminal lock for seconds per 64 KiB).
#[test]
fn rep_floods_cost_about_what_ascii_ones_do() {
    let time = |input: &str| {
        (0..5)
            .map(|_| {
                let mut t = new_term(200, 50);
                let start = std::time::Instant::now();
                for _ in 0..10 {
                    t.advance(input.as_bytes());
                }
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let ascii = time("a\x1b[65535b");
    // Wide characters write twice the cells.
    for (input, factor) in [
        ("\u{e9}\x1b[65535b", 3),
        ("\x1b[4ha\x1b[65535b", 3),
        ("\x1b[4h\u{e9}\x1b[65535b", 3),
        ("\x1b(0q\x1b[65535b", 3),
        ("\u{1F3FB}\x1b[65535b", 3),
        ("\u{6f22}\x1b[65535b", 5),
        ("\u{1F1E6}\x1b[65535b", 5),
    ] {
        let elapsed = time(input);
        assert!(
            elapsed < ascii * factor,
            "{input:?}: {elapsed:?}, ASCII {ascii:?}"
        );
    }
}

// ----- C0 controls -----------------------------------------------------------------

#[test]
fn bel_emits_coalesced_event() {
    let (_, events) = feed(10, 3, b"\x07\x07a\x07");
    assert_eq!(events, [TermEvent::Bell]);
}

#[test]
fn backspace() {
    let t = term(10, 3, b"abc\x08x");
    assert_eq!(screen_str(&t), "abx");
    assert_eq!(cursor(&t), (3, 0));
    assert_eq!(cursor(&term(10, 3, b"\x08\x08")), (0, 0));
}

#[test]
fn backspace_from_pending_wrap_moves_left_of_last_column() {
    let t = term(5, 3, b"abcde\x08x");
    assert_eq!(screen_str(&t), "abcxe");
}

#[test]
fn horizontal_tab() {
    let t = term(20, 3, b"a\tb\tc");
    assert_eq!(cell(&t, 8, 0).c, 'b');
    assert_eq!(cell(&t, 16, 0).c, 'c');
}

#[test]
fn tab_stops_at_last_column() {
    let t = term(10, 3, b"\t\t\t");
    assert_eq!(cursor(&t), (9, 0));
}

#[test]
fn linefeed_scrolls_into_history() {
    let t = term(5, 3, b"a\r\nb\r\nc\r\nd");
    assert_eq!(screen(&t), ["b", "c", "d"]);
    assert_eq!(history(&t), ["a"]);
}

#[test]
fn vertical_tab_and_form_feed_are_line_feeds() {
    let t = term(5, 3, b"a\x0bb\x0cc");
    assert_eq!(screen(&t), ["a", " b", "  c"]);
}

#[test]
fn carriage_return() {
    assert_eq!(screen_str(&term(10, 3, b"abc\rx")), "xbc");
}

#[test]
fn other_c0_controls_are_ignored() {
    assert_eq!(screen_str(&term(10, 3, b"a\x00\x01\x05\x1fb")), "ab");
}

// ----- ESC sequences ---------------------------------------------------------------------

#[test]
fn decsc_decrc() {
    let t = term(10, 3, b"\x1b[2;3H\x1b7\x1b[H\x1b8x");
    assert_eq!(cell(&t, 2, 1).c, 'x');
}

#[test]
fn decrc_without_saved_state_homes() {
    assert_eq!(cursor(&term(10, 3, b"\x1b[3;3H\x1b8")), (0, 0));
}

#[test]
fn decsc_saves_charsets() {
    let t = term(10, 3, b"\x1b(0\x1b7\x1b(B\x1b8q");
    assert_eq!(screen_str(&t), "─");
}

#[test]
fn ind_keeps_column() {
    let t = term(10, 3, b"ab\x1bDc");
    assert_eq!(cell(&t, 2, 1).c, 'c');
}

#[test]
fn nel_moves_to_next_line_start() {
    let t = term(10, 3, b"ab\x1bEc");
    assert_eq!(cell(&t, 0, 1).c, 'c');
}

#[test]
fn ri_at_top_scrolls_down() {
    let t = term(5, 3, b"a\r\nb\x1b[H\x1bM");
    assert_eq!(screen(&t), ["", "a", "b"]);
    assert_eq!(cursor(&t), (0, 0));
}

#[test]
fn ri_moves_up() {
    assert_eq!(cursor(&term(5, 3, b"\x1b[3;2H\x1bM")), (1, 1));
}

#[test]
fn hts_sets_tab_stop() {
    let t = term(20, 3, b"\x1b[3G\x1bH\x1b[G\tx");
    assert_eq!(cell(&t, 2, 0).c, 'x');
}

#[test]
fn tbc_clears_tab_stop() {
    let t = term(20, 3, b"\x1b[9G\x1b[g\x1b[G\tx");
    assert_eq!(cell(&t, 16, 0).c, 'x');
}

#[test]
fn tbc_3_clears_all_tab_stops() {
    assert_eq!(cursor(&term(10, 3, b"\x1b[3g\t")), (9, 0));
}

#[test]
fn decst8c_resets_tab_stops() {
    let t = term(20, 3, b"\x1b[3g\x1b[?5W\tx");
    assert_eq!(cell(&t, 8, 0).c, 'x');
}

#[test]
fn decaln_fills_screen() {
    let t = term(3, 2, b"ab\x1b[2;2H\x1b#8");
    assert_eq!(screen(&t), ["EEE", "EEE"]);
    assert_eq!(cursor(&t), (0, 0));
}

#[test]
fn ris_resets_everything() {
    let t = term(5, 3, b"abc\r\n\r\n\r\nx\x1b[2;2r\x1b(0\x1bc");
    assert_eq!(screen_str(&t), "");
    assert_eq!(cursor(&t), (0, 0));
    assert!(history(&t).is_empty());
    // Charsets and the scroll region are reset.
    let t = term(5, 3, b"\x1b(0\x1b[2;2r\x1bcq\r\n\r\n\r\nz");
    assert_eq!(screen(&t), ["", "", "z"]);
    assert_eq!(history(&t), ["q"]);
}

#[test]
fn keypad_modes() {
    assert!(term(5, 3, b"\x1b=").keyboard_modes().app_keypad);
    assert!(!term(5, 3, b"\x1b=\x1b>").keyboard_modes().app_keypad);
}

// ----- cursor movement --------------------------------------------------------------------

#[test]
fn cup() {
    assert_eq!(cursor(&term(10, 5, b"\x1b[2;3H")), (2, 1));
    assert_eq!(cursor(&term(10, 5, b"\x1b[2;3f")), (2, 1));
}

#[test]
fn cup_defaults_and_zero() {
    assert_eq!(cursor(&term(10, 5, b"\x1b[5;5H\x1b[H")), (0, 0));
    assert_eq!(cursor(&term(10, 5, b"\x1b[5;5H\x1b[0;0H")), (0, 0));
    assert_eq!(cursor(&term(10, 5, b"\x1b[5;5H\x1b[;3H")), (2, 0));
    assert_eq!(cursor(&term(10, 5, b"\x1b[5;5H\x1b[3H")), (0, 2));
}

#[test]
fn cup_clamps_to_screen() {
    assert_eq!(cursor(&term(10, 5, b"\x1b[99;99H")), (9, 4));
    assert_eq!(cursor(&term(10, 5, b"\x1b[65535;65535H")), (9, 4));
}

#[test]
fn relative_moves() {
    let base = b"\x1b[3;6H";
    let t = |s: &[u8]| cursor(&term(10, 5, &[base.as_slice(), s].concat()));
    assert_eq!(t(b"\x1b[A"), (5, 1));
    assert_eq!(t(b"\x1b[2B"), (5, 4));
    assert_eq!(t(b"\x1b[0C"), (6, 2));
    assert_eq!(t(b"\x1b[3D"), (2, 2));
    assert_eq!(t(b"\x1b[99A"), (5, 0));
    assert_eq!(t(b"\x1b[99B"), (5, 4));
    assert_eq!(t(b"\x1b[99C"), (9, 2));
    assert_eq!(t(b"\x1b[99D"), (0, 2));
}

#[test]
fn cnl_cpl() {
    assert_eq!(cursor(&term(10, 5, b"\x1b[3;4H\x1b[E")), (0, 3));
    assert_eq!(cursor(&term(10, 5, b"\x1b[3;4H\x1b[2F")), (0, 0));
}

#[test]
fn cha_hpa_vpa() {
    assert_eq!(cursor(&term(10, 5, b"\x1b[2;2H\x1b[5G")), (4, 1));
    assert_eq!(cursor(&term(10, 5, b"\x1b[2;2H\x1b[7`")), (6, 1));
    assert_eq!(cursor(&term(10, 5, b"\x1b[2;2H\x1b[3d")), (1, 2));
    assert_eq!(cursor(&term(10, 5, b"\x1b[2;2H\x1b[99d")), (1, 4));
}

#[test]
fn hpr_vpr() {
    assert_eq!(cursor(&term(10, 5, b"\x1b[2;2H\x1b[3a\x1b[2e")), (4, 3));
    assert_eq!(cursor(&term(10, 5, b"\x1b[99a\x1b[99e")), (9, 4));
}

#[test]
fn cuu_stops_at_top_margin_inside_region() {
    assert_eq!(cursor(&term(10, 10, b"\x1b[3;8r\x1b[5;1H\x1b[10A")), (0, 2));
    assert_eq!(cursor(&term(10, 10, b"\x1b[3;8r\x1b[2;1H\x1b[10A")), (0, 0));
}

#[test]
fn cud_stops_at_bottom_margin_inside_region() {
    assert_eq!(cursor(&term(10, 10, b"\x1b[3;8r\x1b[5;1H\x1b[10B")), (0, 7));
    assert_eq!(cursor(&term(10, 10, b"\x1b[3;8r\x1b[9;1H\x1b[10B")), (0, 9));
}

#[test]
fn cht_cbt() {
    assert_eq!(cursor(&term(30, 3, b"\x1b[2I")), (16, 0));
    assert_eq!(cursor(&term(30, 3, b"\x1b[2I\x1b[Z")), (8, 0));
    assert_eq!(cursor(&term(30, 3, b"\x1b[5G\x1b[9Z")), (0, 0));
    assert_eq!(cursor(&term(30, 3, b"\x1b[99I")), (29, 0));
}

// ----- erasing -------------------------------------------------------------------------

#[test]
fn ed_below() {
    let t = term(5, 3, &[ABC, b"\x1b[2;3H\x1b[J"].concat());
    assert_eq!(screen(&t), ["abcde", "fg", ""]);
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn ed_above() {
    let t = term(5, 3, &[ABC, b"\x1b[2;3H\x1b[1J"].concat());
    assert_eq!(screen(&t), ["", "   ij", "klmno"]);
}

#[test]
fn ed_all_moves_content_to_scrollback() {
    let t = term(5, 3, &[ABC, b"\x1b[2;3H\x1b[2J"].concat());
    assert_eq!(screen_str(&t), "");
    assert_eq!(cursor(&t), (2, 1));
    assert_eq!(history(&t), ["abcde", "fghij", "klmno"]);
}

#[test]
fn ed_all_pushes_only_up_to_last_content_row() {
    let t = term(5, 3, b"ab\x1b[2J");
    assert_eq!(history(&t), ["ab"]);
    let t = term(5, 3, b"\x1b[2J");
    assert!(history(&t).is_empty());
}

#[test]
fn ed_scrollback() {
    let t = term(5, 3, b"a\r\nb\r\nc\r\nd\x1b[3J");
    assert!(history(&t).is_empty());
    assert_eq!(screen(&t), ["b", "c", "d"]);
    assert_eq!(t.primary_grid().dropped_lines(), 1);
}

#[test]
fn ed_from_pending_wrap_includes_last_column() {
    let t = term(5, 3, b"abcde\x1b[J");
    assert_eq!(screen_str(&t), "abcd");
}

#[test]
fn el() {
    assert_eq!(screen_str(&term(5, 3, b"abcde\x1b[3G\x1b[K")), "ab");
    assert_eq!(screen_str(&term(5, 3, b"abcde\x1b[3G\x1b[1K")), "   de");
    assert_eq!(screen_str(&term(5, 3, b"abcde\x1b[3G\x1b[2K")), "");
}

#[test]
fn el_clears_soft_wrap() {
    let t = term(5, 3, b"abcdefg\x1b[1;3H\x1b[K");
    assert!(!t.grid().screen_row(0).unwrap().is_wrapped());
}

#[test]
fn el_splits_wide_char() {
    let t = term(10, 3, "a漢b\x1b[3G\x1b[K".as_bytes());
    assert_eq!(screen_str(&t), "a");
    assert!(!cell(&t, 1, 0).flags.contains(CellFlags::WIDE));
}

#[test]
fn ech() {
    let t = term(5, 3, b"abcde\x1b[2G\x1b[2X");
    assert_eq!(screen_str(&t), "a  de");
    assert_eq!(cursor(&t), (1, 0));
    assert_eq!(screen_str(&term(5, 3, b"abcde\x1b[2G\x1b[99X")), "a");
    assert_eq!(screen_str(&term(5, 3, b"abcde\x1b[2G\x1b[0X")), "a cde");
}

// ----- inserting and deleting ------------------------------------------------------------

#[test]
fn ich() {
    let t = term(5, 3, b"abcde\x1b[2G\x1b[2@");
    assert_eq!(screen_str(&t), "a  bc");
    assert_eq!(cursor(&t), (1, 0));
    assert_eq!(screen_str(&term(5, 3, b"abcde\x1b[2G\x1b[@")), "a bcd");
}

#[test]
fn dch() {
    assert_eq!(screen_str(&term(5, 3, b"abcde\x1b[2G\x1b[2P")), "ade");
    assert_eq!(screen_str(&term(5, 3, b"abcde\x1b[2G\x1b[99P")), "a");
}

#[test]
fn ich_dch_split_wide_chars() {
    // Deleting the right half of a wide char blanks the left half.
    assert_eq!(
        screen_str(&term(6, 3, "漢字\x1b[2G\x1b[P".as_bytes())),
        " 字"
    );
    // A wide char pushed past the edge is dropped, not split.
    let t = term(4, 3, "ab漢\x1b[1G\x1b[@".as_bytes());
    assert_eq!(screen_str(&t), " ab");
    assert!(!cell(&t, 3, 0).flags.contains(CellFlags::WIDE));
}

#[test]
fn il() {
    let t = term(5, 4, &[ROWS4, b"\x1b[2;3H\x1b[L"].concat());
    assert_eq!(screen(&t), ["a", "", "b", "c"]);
    assert_eq!(cursor(&t), (0, 1));
}

#[test]
fn dl() {
    let t = term(5, 4, &[ROWS4, b"\x1b[2;1H\x1b[M"].concat());
    assert_eq!(screen(&t), ["a", "c", "d", ""]);
    assert!(history(&t).is_empty());
}

#[test]
fn il_dl_within_scroll_region() {
    let t = term(5, 4, &[ROWS4, b"\x1b[2;3r\x1b[2;1H\x1b[L"].concat());
    assert_eq!(screen(&t), ["a", "", "b", "d"]);
    let t = term(5, 4, &[ROWS4, b"\x1b[2;3r\x1b[2;1H\x1b[M"].concat());
    assert_eq!(screen(&t), ["a", "c", "", "d"]);
    let t = term(5, 4, &[ROWS4, b"\x1b[2;3r\x1b[2;1H\x1b[9L"].concat());
    assert_eq!(screen(&t), ["a", "", "", "d"]);
}

#[test]
fn il_dl_outside_scroll_region_are_ignored() {
    let t = term(
        5,
        4,
        &[ROWS4, b"\x1b[2;3r\x1b[4;1H\x1b[L\x1b[1;1H\x1b[M"].concat(),
    );
    assert_eq!(screen(&t), ["a", "b", "c", "d"]);
}

#[test]
fn su_sd() {
    let t = term(5, 3, b"a\r\nb\r\nc\x1b[S");
    assert_eq!(screen(&t), ["b", "c", ""]);
    assert_eq!(history(&t), ["a"]);
    let t = term(5, 3, b"a\r\nb\r\nc\x1b[T");
    assert_eq!(screen(&t), ["", "a", "b"]);
    let t = term(5, 3, b"a\r\nb\r\nc\x1b[9S");
    assert_eq!(screen_str(&t), "");
    assert_eq!(history(&t), ["a", "b", "c"]);
}

#[test]
fn su_does_not_move_cursor() {
    assert_eq!(cursor(&term(5, 3, b"\x1b[2;3H\x1b[S")), (2, 1));
}

#[test]
fn su_in_region_has_no_history() {
    let t = term(5, 4, &[ROWS4, b"\x1b[2;3r\x1b[S"].concat());
    assert_eq!(screen(&t), ["a", "c", "", "d"]);
    assert!(history(&t).is_empty());
}

#[test]
fn region_at_top_feeds_history() {
    // tmux/vim-style status line at the bottom: lines scrolled off the
    // top still go to scrollback (like xterm and kitty).
    let t = term(5, 4, &[ROWS4, b"\x1b[1;3r\x1b[3;1H\n"].concat());
    assert_eq!(screen(&t), ["b", "c", "", "d"]);
    assert_eq!(history(&t), ["a"]);
}

#[test]
fn linefeed_in_region_scrolls_region() {
    let t = term(5, 4, &[ROWS4, b"\x1b[2;3r\x1b[3;1H\n"].concat());
    assert_eq!(screen(&t), ["a", "c", "", "d"]);
    assert_eq!(cursor(&t), (0, 2));
}

#[test]
fn linefeed_below_region_stops_at_last_row() {
    let t = term(5, 4, &[ROWS4, b"\x1b[1;2r\x1b[4;1H\n\nx"].concat());
    assert_eq!(screen(&t), ["a", "b", "c", "x"]);
}

#[test]
fn ri_in_region_scrolls_region_down() {
    let t = term(5, 4, &[ROWS4, b"\x1b[2;3r\x1b[2;1H\x1bM"].concat());
    assert_eq!(screen(&t), ["a", "", "b", "d"]);
}

#[test]
fn decstbm_homes_cursor() {
    assert_eq!(cursor(&term(10, 5, b"\x1b[5;5H\x1b[2;3r")), (0, 0));
}

#[test]
fn decstbm_invalid_is_ignored() {
    // A one-line region is rejected, so LF at row 3 does not scroll.
    let t = term(5, 4, &[ROWS4, b"\x1b[3;3r\x1b[3;1H\nx"].concat());
    assert_eq!(screen(&t), ["a", "b", "c", "x"]);
}

#[test]
fn decstbm_default_resets_region() {
    let t = term(5, 4, &[ROWS4, b"\x1b[2;3r\x1b[r\x1b[4;1H\n"].concat());
    assert_eq!(screen(&t), ["b", "c", "d", ""]);
}

#[test]
fn scosc_scorc() {
    let t = term(10, 3, b"\x1b[2;3H\x1b[s\x1b[H\x1b[ux");
    assert_eq!(cell(&t, 2, 1).c, 'x');
}

#[test]
fn scroll_fill_rows_have_new_generation() {
    let mut t = new_term(5, 3);
    t.advance(b"a\r\nb\r\nc");
    let before = t.generation();
    t.advance(b"\r\n");
    let row = t.grid().screen_row(2).unwrap();
    assert!(row.generation() > before);
    assert!(t.grid().screen_row(0).unwrap().generation() <= before);
    assert!(!RowFlags::empty().contains(RowFlags::WRAPPED));
}
