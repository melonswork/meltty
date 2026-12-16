//! Selection: types, text, anchoring, invalidation and snapshot ranges.

mod common;

use common::*;
use meltty_term::{
    Point, RenderSnapshot, SelectionRange, SelectionType, Side, TermConfig, Terminal,
};

fn p(line: u64, col: usize) -> Point {
    Point::new(line, col)
}

/// Select from `a` (left side) to `b` (right side) with `ty`.
fn select(t: &mut Terminal, ty: SelectionType, a: Point, b: Point) -> Option<String> {
    t.start_selection(ty, a, Side::Left);
    t.update_selection(b, Side::Right);
    t.selection_text()
}

fn text(t: &mut Terminal, a: Point, b: Point) -> Option<String> {
    select(t, SelectionType::Simple, a, b)
}

// ----- simple ------------------------------------------------------------------------------

#[test]
fn simple_selection_within_a_row() {
    let mut t = term(20, 4, b"hello world");
    assert_eq!(text(&mut t, p(0, 6), p(0, 10)).as_deref(), Some("world"));
    assert_eq!(
        t.selection_range(),
        Some(SelectionRange::new(p(0, 6), p(0, 10), false))
    );
}

#[test]
fn simple_selection_backwards() {
    let mut t = term(20, 4, b"hello world");
    t.start_selection(SelectionType::Simple, p(0, 4), Side::Right);
    t.update_selection(p(0, 0), Side::Left);
    assert_eq!(t.selection_text().as_deref(), Some("hello"));
}

#[test]
fn simple_selection_sides() {
    let mut t = term(20, 4, b"abcdef");
    // Left half of b to left half of e: b, c, d.
    t.start_selection(SelectionType::Simple, p(0, 1), Side::Left);
    t.update_selection(p(0, 4), Side::Left);
    assert_eq!(t.selection_text().as_deref(), Some("bcd"));
    // Right half of b to right half of e: c, d, e.
    t.start_selection(SelectionType::Simple, p(0, 1), Side::Right);
    t.update_selection(p(0, 4), Side::Right);
    assert_eq!(t.selection_text().as_deref(), Some("cde"));
}

#[test]
fn click_without_drag_selects_nothing() {
    let mut t = term(20, 4, b"abc");
    t.start_selection(SelectionType::Simple, p(0, 1), Side::Left);
    assert!(t.selection().is_some());
    assert_eq!(t.selection_range(), None);
    assert_eq!(t.selection_text(), None);
    t.update_selection(p(0, 1), Side::Right);
    assert_eq!(t.selection_text().as_deref(), Some("b"));
}

#[test]
fn simple_selection_across_rows_joins_with_newlines() {
    let mut t = term(20, 4, b"one\r\ntwo\r\nthree");
    assert_eq!(
        text(&mut t, p(0, 1), p(2, 2)).as_deref(),
        Some("ne\ntwo\nthr")
    );
}

#[test]
fn trailing_blanks_are_trimmed() {
    let mut t = term(10, 4, b"ab   \r\ncd");
    assert_eq!(text(&mut t, p(0, 0), p(1, 9)).as_deref(), Some("ab\ncd"));
    assert_eq!(
        text(&mut t, p(0, 0), p(0, 9)).as_deref(),
        Some("ab"),
        "past the end of the text"
    );
}

#[test]
fn inner_spaces_are_kept() {
    let mut t = term(20, 4, b"a  b");
    assert_eq!(text(&mut t, p(0, 0), p(0, 2)).as_deref(), Some("a"));
    assert_eq!(text(&mut t, p(0, 0), p(0, 3)).as_deref(), Some("a  b"));
}

#[test]
fn soft_wrapped_rows_join_without_newline() {
    let mut t = term(5, 4, b"abcdefgh\r\nxy");
    assert_eq!(
        text(&mut t, p(0, 0), p(2, 4)).as_deref(),
        Some("abcdefgh\nxy")
    );
}

#[test]
fn spaces_at_a_soft_wrap_are_kept() {
    let mut t = term(5, 4, b"abcd efgh");
    assert_eq!(text(&mut t, p(0, 0), p(1, 4)).as_deref(), Some("abcd efgh"));
    let mut t = term(5, 4, b"abcd  fgh");
    assert_eq!(text(&mut t, p(0, 0), p(1, 4)).as_deref(), Some("abcd  fgh"));
}

#[test]
fn wide_characters_are_selected_whole() {
    let mut t = term(20, 4, "a漢字b".as_bytes());
    // From the spacer of 漢 to the first half of 字.
    assert_eq!(text(&mut t, p(0, 2), p(0, 3)).as_deref(), Some("漢字"));
    assert_eq!(
        t.selection_range(),
        Some(SelectionRange::new(p(0, 1), p(0, 4), false))
    );
}

#[test]
fn leading_wide_spacers_are_skipped() {
    // "abcd" then 漢 does not fit in the last column and wraps.
    let mut t = term(5, 4, "abcd漢x".as_bytes());
    assert_eq!(text(&mut t, p(0, 0), p(1, 4)).as_deref(), Some("abcd漢x"));
}

#[test]
fn grapheme_clusters_are_copied_whole() {
    let input = "e\u{301}👍🏽x";
    let mut t = term(20, 4, input.as_bytes());
    assert_eq!(text(&mut t, p(0, 0), p(0, 19)).as_deref(), Some(input));
}

// ----- block -------------------------------------------------------------------------------

#[test]
fn block_selection() {
    let mut t = term(20, 4, b"abcdef\r\nghijkl\r\nmnopqr");
    assert_eq!(
        select(&mut t, SelectionType::Block, p(0, 1), p(2, 3)).as_deref(),
        Some("bcd\nhij\nnop")
    );
    t.start_selection(SelectionType::Block, p(2, 3), Side::Right);
    t.update_selection(p(0, 1), Side::Left);
    assert_eq!(
        t.selection_text().as_deref(),
        Some("bcd\nhij\nnop"),
        "any corner order"
    );
    // Sides: from the left half of d to the right half of b: only c.
    t.start_selection(SelectionType::Block, p(2, 3), Side::Left);
    t.update_selection(p(0, 1), Side::Right);
    assert_eq!(t.selection_text().as_deref(), Some("c\ni\no"));
}

#[test]
fn block_selection_breaks_soft_wraps_and_trims() {
    let mut t = term(4, 4, b"abcdefgh\r\nij");
    assert_eq!(
        select(&mut t, SelectionType::Block, p(0, 1), p(2, 3)).as_deref(),
        Some("bcd\nfgh\nj")
    );
}

#[test]
fn block_selection_columns_in_snapshot() {
    let mut t = term(20, 4, b"abcdef\r\nghijkl");
    t.start_selection(SelectionType::Block, p(0, 4), Side::Right);
    t.update_selection(p(1, 2), Side::Left);
    let mut s = RenderSnapshot::new();
    s.update(&t);
    assert_eq!(s.rows()[0].selection(), Some(2..5));
    assert_eq!(s.rows()[1].selection(), Some(2..5));
    assert_eq!(s.rows()[2].selection(), None);
}

// ----- semantic ----------------------------------------------------------------------------

#[test]
fn semantic_selection_selects_words() {
    let mut t = term(40, 4, b"echo hello-world (foo) bar");
    assert_eq!(
        select(&mut t, SelectionType::Semantic, p(0, 7), p(0, 7)).as_deref(),
        Some("hello-world")
    );
    assert_eq!(
        select(&mut t, SelectionType::Semantic, p(0, 19), p(0, 19)).as_deref(),
        Some("foo"),
        "parentheses separate"
    );
    assert_eq!(
        select(&mut t, SelectionType::Semantic, p(0, 1), p(0, 7)).as_deref(),
        Some("echo hello-world"),
        "dragging extends by words"
    );
}

#[test]
fn semantic_selection_on_a_separator_selects_it() {
    let mut t = term(40, 4, b"a (b)");
    assert_eq!(
        select(&mut t, SelectionType::Semantic, p(0, 2), p(0, 2)).as_deref(),
        Some("(")
    );
}

#[test]
fn semantic_selection_crosses_soft_wraps() {
    let mut t = term(5, 4, b"ab cdefghi jk");
    // "ab cd" / "efghi" / " jk"
    assert_eq!(
        select(&mut t, SelectionType::Semantic, p(1, 2), p(1, 2)).as_deref(),
        Some("cdefghi")
    );
}

#[test]
fn semantic_selection_with_wide_characters() {
    let mut t = term(20, 4, "x 漢字ab y".as_bytes());
    assert_eq!(
        select(&mut t, SelectionType::Semantic, p(0, 3), p(0, 3)).as_deref(),
        Some("漢字ab")
    );
}

#[test]
fn semantic_separators_are_configurable() {
    let config = TermConfig {
        word_separators: "-".into(),
        ..TermConfig::default()
    };
    let mut t = new_term_with(40, 4, config);
    t.advance(b"a(hello-world)");
    assert_eq!(
        select(&mut t, SelectionType::Semantic, p(0, 3), p(0, 3)).as_deref(),
        Some("a(hello")
    );
}

// ----- growing by words --------------------------------------------------------------------

#[test]
fn next_word_end_finishes_the_word_then_takes_the_next() {
    let t = term(40, 4, b"foobar baz, (qux)");
    // Inside "foobar": its end.
    assert_eq!(t.next_word_end(p(0, 2)), Some(p(0, 5)));
    // At its end: past the blank to the end of "baz" (the comma ends it).
    assert_eq!(t.next_word_end(p(0, 5)), Some(p(0, 9)));
    // Past ", (" to "qux".
    assert_eq!(t.next_word_end(p(0, 9)), Some(p(0, 15)));
    assert_eq!(t.next_word_end(p(0, 15)), None, "nothing after");
}

#[test]
fn previous_word_start_mirrors_it() {
    let t = term(40, 4, b"foobar baz, (qux)");
    assert_eq!(t.previous_word_start(p(0, 9)), Some(p(0, 7)));
    assert_eq!(t.previous_word_start(p(0, 7)), Some(p(0, 0)));
    assert_eq!(
        t.previous_word_start(p(0, 13)),
        Some(p(0, 7)),
        "past \", (\""
    );
    assert_eq!(
        t.previous_word_start(p(0, 0)),
        None,
        "the start of the buffer"
    );
}

#[test]
fn growing_by_words_crosses_soft_wraps_and_line_ends() {
    // "ab cd" / "efghi" / " jk", then "next" on its own line.
    let t = term(5, 6, b"ab cdefghi jk\r\nnext");
    assert_eq!(
        t.next_word_end(p(0, 3)),
        Some(p(1, 4)),
        "cd|efghi is a word"
    );
    assert_eq!(t.next_word_end(p(1, 4)), Some(p(2, 2)));
    assert_eq!(
        t.next_word_end(p(2, 2)),
        Some(p(3, 3)),
        "onto the next line"
    );
    assert_eq!(t.previous_word_start(p(1, 0)), Some(p(0, 3)));
    assert_eq!(t.previous_word_start(p(3, 0)), Some(p(2, 1)));
    // The last cell of the buffer has nothing after it.
    let last = p(t.grid().end_line() - 1, 4);
    assert_eq!(t.next_word_end(last), None);
}

#[test]
fn growing_by_words_takes_wide_characters_whole() {
    let t = term(20, 4, "x 漢字 y".as_bytes());
    // "漢字" is in columns 2–5: the end is the spacer of 字.
    assert_eq!(t.next_word_end(p(0, 0)), Some(p(0, 5)));
    assert_eq!(t.previous_word_start(p(0, 7)), Some(p(0, 2)));
}

#[test]
fn growing_by_words_uses_the_word_separators() {
    let config = TermConfig {
        word_separators: "-".into(),
        ..TermConfig::default()
    };
    let mut t = new_term_with(40, 4, config);
    t.advance(b"a(hello-world)");
    assert_eq!(t.next_word_end(p(0, 0)), Some(p(0, 6)), "( is no separator");
    assert_eq!(t.next_word_end(p(0, 6)), Some(p(0, 13)));
}

#[test]
fn a_screen_of_blanks_ends_the_search_for_a_word() {
    let t = term(200, 100, b"x");
    assert_eq!(t.next_word_end(p(0, 0)), None);
    let t = term(20, 4, b"x\r\n\r\n\r\ny");
    assert_eq!(t.next_word_end(p(0, 0)), Some(p(3, 0)), "a few blank lines");
}

// ----- lines -------------------------------------------------------------------------------

#[test]
fn line_selection() {
    let mut t = term(20, 4, b"one\r\ntwo\r\nthree");
    assert_eq!(
        select(&mut t, SelectionType::Lines, p(1, 2), p(1, 2)).as_deref(),
        Some("two")
    );
    assert_eq!(
        select(&mut t, SelectionType::Lines, p(2, 0), p(0, 1)).as_deref(),
        Some("one\ntwo\nthree")
    );
}

#[test]
fn line_selection_extends_across_soft_wraps() {
    let mut t = term(4, 5, b"x\r\nabcdefghij\r\ny");
    assert_eq!(
        select(&mut t, SelectionType::Lines, p(2, 1), p(2, 1)).as_deref(),
        Some("abcdefghij")
    );
    assert_eq!(
        t.selection_range(),
        Some(SelectionRange::new(p(1, 0), p(3, 3), false))
    );
}

// ----- select all --------------------------------------------------------------------------

#[test]
fn select_all_covers_history_and_screen() {
    let mut t = term(10, 2, b"1\r\n2\r\n3\r\n4");
    assert!(t.select_all());
    assert_eq!(t.selection_text().as_deref(), Some("1\n2\n3\n4"));
}

#[test]
fn select_all_ends_at_the_last_line_with_text() {
    let mut t = term(10, 5, b"one\r\n\r\ntwo\r\n");
    assert!(t.select_all());
    assert_eq!(t.selection_text().as_deref(), Some("one\n\ntwo"));
    assert_eq!(
        t.selection_range(),
        Some(SelectionRange::new(p(0, 0), p(2, 9), false))
    );
}

#[test]
fn select_all_keeps_soft_wraps_joined() {
    let mut t = term(4, 4, b"abcdefg\r\nh");
    assert!(t.select_all());
    assert_eq!(t.selection_text().as_deref(), Some("abcdefg\nh"));
}

#[test]
fn select_all_without_text() {
    let mut t = term(10, 3, b"");
    t.select(SelectionType::Simple, p(0, 0), p(0, 3));
    assert!(!t.select_all());
    assert_eq!(t.selection(), None);
}

#[test]
fn select_all_on_the_alternate_screen() {
    let mut t = term(10, 3, b"shell\r\n\x1b[?1049h\x1b[Happ");
    assert!(t.select_all());
    assert_eq!(t.selection_text().as_deref(), Some("app"));
}

// ----- anchoring ---------------------------------------------------------------------------

#[test]
fn selection_survives_scrolling() {
    let mut t = term(10, 3, b"one\r\ntwo\r\nthree");
    text(&mut t, p(1, 0), p(1, 2));
    t.advance(b"\r\nfour\r\nfive");
    assert_eq!(t.selection_text().as_deref(), Some("two"));
    let range = t.selection_range().unwrap();
    assert!(
        range.start.line < t.grid().screen_top_line(),
        "now in history"
    );
}

#[test]
fn selection_is_trimmed_as_history_is_dropped() {
    let config = TermConfig {
        scrollback_lines: 1,
        ..TermConfig::default()
    };
    let mut t = new_term_with(10, 2, config);
    t.advance(b"a\r\nb");
    text(&mut t, p(0, 0), p(1, 0));
    t.advance(b"\r\nc");
    assert_eq!(t.selection_text().as_deref(), Some("a\nb"));
    t.advance(b"\r\nd");
    assert_eq!(t.selection_text().as_deref(), Some("b"), "line 0 dropped");
    t.advance(b"\r\ne\r\nf");
    assert_eq!(t.selection_text(), None, "all gone");
}

#[test]
fn viewport_points_follow_the_display_offset() {
    let mut t = term(10, 2, b"1\r\n2\r\n3\r\n4");
    assert_eq!(t.viewport_point(1, 0), p(2, 1));
    t.scroll_display(meltty_term::Scroll::Delta(1));
    assert_eq!(t.viewport_point(1, 0), p(1, 1));
    assert_eq!(t.viewport_point(99, 99), p(2, 9), "clamped to the grid");
}

#[test]
fn selection_follows_reflow() {
    let mut t = term(10, 5, b"0123456789abcdef\r\nnext");
    // "0123456789" / "abcdef" / "next": select "89abc".
    assert_eq!(text(&mut t, p(0, 8), p(1, 2)).as_deref(), Some("89abc"));
    t.resize(size(20, 5));
    assert_eq!(t.selection_text().as_deref(), Some("89abc"));
    t.resize(size(4, 5));
    assert_eq!(t.selection_text().as_deref(), Some("89abc"));
}

#[test]
fn selection_resize_without_reflow_on_alt_screen() {
    let mut t = term(10, 4, b"\x1b[?1049habcdefgh\r\nxyz");
    assert_eq!(
        text(&mut t, p(0, 2), p(1, 1)).as_deref(),
        Some("cdefgh\nxy")
    );
    t.resize(size(5, 4));
    assert_eq!(t.selection_text().as_deref(), Some("cde\nxy"));
}

#[test]
fn selection_cleared_when_its_ends_are_cut_off() {
    let mut t = term(10, 4, b"\x1b[?1049ha\r\nb\r\nc\r\nd");
    text(&mut t, p(0, 0), p(3, 0));
    t.resize(size(10, 2));
    assert_eq!(t.selection(), None);
}

// ----- invalidation ------------------------------------------------------------------------

#[test]
fn writing_into_the_selection_clears_it() {
    let mut t = term(10, 4, b"one\r\ntwo\r\nthree");
    text(&mut t, p(0, 0), p(1, 2));
    t.advance(b"\x1b[1;2HX");
    assert_eq!(t.selection(), None);
}

#[test]
fn writing_elsewhere_keeps_it() {
    let mut t = term(10, 4, b"one\r\ntwo\r\nthree");
    text(&mut t, p(0, 0), p(1, 2));
    t.advance(b"\x1b[3;1Hxx\r\nfour");
    assert_eq!(t.selection_text().as_deref(), Some("one\ntwo"));
}

#[test]
fn erasing_the_selection_clears_it() {
    let mut t = term(10, 4, b"one\r\ntwo");
    text(&mut t, p(0, 0), p(0, 2));
    t.advance(b"\x1b[1;1H\x1b[K");
    assert_eq!(t.selection(), None);
}

#[test]
fn clearing_the_screen_keeps_a_selection_moved_into_history() {
    // ED 2 on the primary screen scrolls the text into history first.
    let mut t = term(10, 4, b"one\r\ntwo");
    text(&mut t, p(0, 0), p(0, 2));
    t.advance(b"\x1b[2J");
    assert_eq!(t.selection_text().as_deref(), Some("one"));
    let mut t = term(10, 4, b"\x1b[?1049hone\r\ntwo");
    text(&mut t, p(0, 0), p(0, 2));
    t.advance(b"\x1b[2J");
    assert_eq!(t.selection(), None, "the alternate screen has no history");
}

#[test]
fn screen_switch_and_reset_clear_the_selection() {
    let mut t = term(10, 4, b"one");
    text(&mut t, p(0, 0), p(0, 2));
    t.advance(b"\x1b[?1049h");
    assert_eq!(t.selection(), None);
    text(&mut t, p(0, 0), p(0, 2));
    t.advance(b"\x1b[?1049l");
    assert_eq!(t.selection(), None);
    text(&mut t, p(0, 0), p(0, 2));
    t.advance(b"\x1bc");
    assert_eq!(t.selection(), None);
}

#[test]
fn scrolling_a_region_under_the_selection_clears_it() {
    let mut t = term(10, 4, b"a\r\nb\r\nc\r\nd\x1b[2;3r");
    text(&mut t, p(1, 0), p(1, 0));
    t.advance(b"\x1b[3;1H\n");
    assert_eq!(t.selection(), None);
}

#[test]
fn line_selection_in_a_long_line_in_history_survives_output() {
    // A 50-character line over five rows, then enough lines to push it
    // into history.
    let long = "0123456789".repeat(5);
    let mut t = term(10, 3, format!("{long}\r\na\r\nb\r\nc").as_bytes());
    select(&mut t, SelectionType::Lines, p(2, 3), p(2, 3));
    for _ in 0..20 {
        t.advance(b"\r\nmore output");
    }
    assert_eq!(t.selection_text().as_deref(), Some(long.as_str()));
}

#[test]
fn line_selection_is_cleared_when_its_line_changes_on_the_screen() {
    // A line still being written: its first rows are in history, its
    // end on the screen.
    let mut t = term(10, 2, "0123456789".repeat(4).as_bytes());
    assert!(t.grid().screen_top_line() > 1);
    select(&mut t, SelectionType::Lines, p(0, 3), p(0, 3));
    for _ in 0..3 {
        // Output that changes no row.
        t.advance(b"\x1b[s\x1b[u");
        assert!(t.selection().is_some());
    }
    t.advance(b"\x1b[2;1HX");
    assert_eq!(t.selection(), None);
}

#[test]
fn clear_selection() {
    let mut t = term(10, 4, b"one");
    text(&mut t, p(0, 0), p(0, 2));
    t.clear_selection();
    assert_eq!(t.selection(), None);
    assert_eq!(t.selection_text(), None);
}

#[test]
fn select_and_text_between() {
    let mut t = term(10, 4, b"one\r\ntwo");
    t.select(SelectionType::Simple, p(1, 2), p(0, 1));
    assert_eq!(t.selection_text().as_deref(), Some("ne\ntwo"));
    assert_eq!(t.text_between(p(0, 0), p(1, 0)), "one\nt");
}

// ----- snapshot ----------------------------------------------------------------------------

#[test]
fn snapshot_rows_carry_selected_columns() {
    let mut t = term(10, 4, b"one\r\ntwo\r\nthree");
    let mut s = RenderSnapshot::new();
    s.update(&t);
    assert!(s.rows().iter().all(|r| r.selection().is_none()));
    text(&mut t, p(0, 1), p(2, 1));
    s.update(&t);
    let ranges: Vec<_> = s.rows().iter().map(|r| r.selection()).collect();
    assert_eq!(ranges, [Some(1..10), Some(0..10), Some(0..2), None]);
    let damaged: Vec<usize> = s.damaged_rows().collect();
    assert_eq!(damaged, [0, 1, 2], "selection changes damage rows");
    s.update(&t);
    assert_eq!(s.damaged_rows().count(), 0);
    t.update_selection(p(1, 1), Side::Right);
    s.update(&t);
    let damaged: Vec<usize> = s.damaged_rows().collect();
    assert_eq!(damaged, [1, 2]);
}

#[test]
fn snapshot_selection_follows_the_viewport() {
    let mut t = term(10, 2, b"1\r\n2\r\n3\r\n4");
    text(&mut t, p(0, 0), p(0, 0));
    let mut s = RenderSnapshot::new();
    s.update(&t);
    assert!(s.rows().iter().all(|r| r.selection().is_none()));
    t.scroll_display(meltty_term::Scroll::Top);
    s.update(&t);
    assert_eq!(s.rows()[0].selection(), Some(0..1));
}

#[test]
fn absurd_points_do_not_panic() {
    let mut t = term(10, 4, b"one\r\ntwo");
    let far = p(u64::MAX, usize::MAX);
    for ty in [
        SelectionType::Simple,
        SelectionType::Block,
        SelectionType::Semantic,
        SelectionType::Lines,
    ] {
        for side in [Side::Left, Side::Right] {
            for (a, b) in [(far, far), (p(0, 0), far), (far, p(0, 0)), (p(9, 9), far)] {
                t.start_selection(ty, a, side);
                t.update_selection(b, Side::Right);
                let _ = t.selection_text();
                t.update_selection(b, Side::Left);
                let _ = t.selection_text();
                let mut s = RenderSnapshot::new();
                s.update(&t);
            }
        }
    }
    t.start_selection(SelectionType::Simple, p(0, 0), Side::Left);
    t.update_selection(far, Side::Right);
    assert_eq!(
        t.selection_text().as_deref(),
        Some("one\ntwo\n\n"),
        "empty rows are empty lines"
    );
    t.resize(size(5, 2));
    t.advance(b"more\r\noutput");
}
