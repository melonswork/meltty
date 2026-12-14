//! Resizing: reflow of the primary screen, height changes, the alternate
//! screen, and the state that resets or follows along.

mod common;

use common::*;
use meltty_term::{CellFlags, Grid, RowFlags, Scroll, TermConfig, Terminal};

/// Feed `input` into a `cols`×`rows` terminal, then resize it.
fn resized(cols: u16, rows: u16, input: &[u8], new_cols: u16, new_rows: u16) -> Terminal {
    let mut t = term(cols, rows, input);
    t.resize(size(new_cols, new_rows));
    check_invariants(&t);
    t
}

/// Rows of the screen with a `+` after soft-wrapped ones.
fn wrapped_screen(t: &Terminal) -> Vec<String> {
    t.grid()
        .screen()
        .map(|(_, row)| {
            let mut s = row.text();
            if row.is_wrapped() {
                s.push('+');
            }
            s
        })
        .collect()
}

/// Structural invariants every grid must keep, whatever happened to it.
fn check_grid(g: &Grid) {
    assert!(g.history_len() <= g.max_history(), "history over its limit");
    assert!(
        g.display_offset() <= g.history_len(),
        "viewport past history"
    );
    assert_eq!(g.viewport().len(), g.rows());
    assert_eq!(g.screen().len(), g.rows());
    for (line, row) in g.lines() {
        assert_eq!(row.len(), g.cols(), "line {line} has the wrong width");
        let cells = row.cells();
        for (x, cell) in cells.iter().enumerate() {
            if cell.flags.contains(CellFlags::WIDE) {
                assert!(
                    cells
                        .get(x + 1)
                        .is_some_and(|c| c.flags.contains(CellFlags::WIDE_SPACER)),
                    "line {line}: wide cell {x} without spacer"
                );
            }
            if cell.flags.contains(CellFlags::WIDE_SPACER) {
                assert!(
                    x > 0 && cells[x - 1].flags.contains(CellFlags::WIDE),
                    "line {line}: spacer {x} without wide cell"
                );
            }
        }
    }
}

fn check_invariants(t: &Terminal) {
    check_grid(t.primary_grid());
    check_grid(t.grid());
    let c = t.cursor();
    assert!(c.col < t.cols(), "cursor column out of range");
    assert!(c.row < t.rows(), "cursor row out of range");
}

// ----- width changes: reflow ---------------------------------------------------------

#[test]
fn narrowing_wraps_long_lines() {
    let t = resized(10, 3, b"abcdefghij\r\nxy", 4, 5);
    assert_eq!(wrapped_screen(&t), ["abcd+", "efgh+", "ij", "xy", ""]);
    assert_eq!(cursor(&t), (2, 3));
}

#[test]
fn widening_rejoins_wrapped_lines() {
    let t = term(4, 4, b"abcdefghij\r\nxy");
    assert_eq!(wrapped_screen(&t), ["abcd+", "efgh+", "ij", "xy"]);
    let mut t = t;
    t.resize(size(10, 4));
    check_invariants(&t);
    assert_eq!(wrapped_screen(&t), ["abcdefghij", "xy", "", ""]);
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn hard_line_breaks_are_kept() {
    let t = resized(10, 4, b"abc\r\ndef", 20, 4);
    assert_eq!(screen_str(&t), "abc|def");
    assert!(!t.grid().screen_row(0).unwrap().is_wrapped());
}

#[test]
fn narrow_then_widen_round_trips() {
    let input = b"one two three four five six\r\nseven\r\n$ ";
    let before = term(30, 6, input);
    let mut t = term(30, 6, input);
    t.resize(size(7, 6));
    check_invariants(&t);
    t.resize(size(30, 6));
    check_invariants(&t);
    assert_eq!(screen(&t), screen(&before));
    assert_eq!(cursor(&t), cursor(&before));
    assert!(history(&t).is_empty());
}

#[test]
fn cursor_stays_on_its_character() {
    // The cursor sits on the `f` of the first line.
    let t = resized(10, 3, b"abcdefghij\r\nxy\x1b[1;6H", 3, 6);
    assert_eq!(wrapped_screen(&t), ["abc+", "def+", "ghi+", "j", "xy", ""]);
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn cursor_after_text_keeps_its_offset() {
    // Cursor three columns past the end of the prompt.
    let t = resized(10, 3, b"$ ls\x1b[3C", 4, 3);
    assert_eq!(wrapped_screen(&t), ["$ ls+", "", ""]);
    assert_eq!(cursor(&t), (3, 1));
}

#[test]
fn printing_after_reflow_continues_the_line() {
    let mut t = term(10, 3, b"abcdefgh");
    t.resize(size(5, 3));
    t.advance(b"XY");
    check_invariants(&t);
    assert_eq!(wrapped_screen(&t), ["abcde+", "fghXY", ""]);
    assert!(t.cursor().pending_wrap);
    t.resize(size(20, 3));
    assert_eq!(wrapped_screen(&t), ["abcdefghXY", "", ""]);
    assert_eq!(cursor(&t), (10, 0));
    assert!(!t.cursor().pending_wrap);
}

#[test]
fn pending_wrap_survives_widening_as_next_column() {
    let mut t = term(5, 3, b"abcde");
    assert!(t.cursor().pending_wrap);
    t.resize(size(10, 3));
    assert_eq!(cursor(&t), (5, 0));
    assert!(!t.cursor().pending_wrap);
    t.advance(b"f");
    assert_eq!(wrapped_screen(&t), ["abcdef", "", ""]);
}

#[test]
fn cursor_after_text_that_fills_the_new_width_goes_to_the_next_row() {
    // "abcde+" "fgh" with the cursor after `h` (no pending wrap): the
    // cursor keeps its offset in the logical line, so with `h` in the
    // last column it starts a new row, as if the line had wrapped.
    let mut t = term(5, 3, b"abcdefgh");
    t.resize(size(4, 3));
    assert_eq!(wrapped_screen(&t), ["abcd+", "efgh+", ""]);
    assert_eq!(cursor(&t), (0, 2));
    assert!(!t.cursor().pending_wrap);
    t.advance(b"i");
    assert_eq!(wrapped_screen(&t), ["abcd+", "efgh+", "i"]);
}

#[test]
fn pending_wrap_at_new_last_column_is_kept() {
    let mut t = term(8, 3, b"abcdefgh");
    assert!(t.cursor().pending_wrap);
    t.resize(size(4, 3));
    assert_eq!(wrapped_screen(&t), ["abcd+", "efgh", ""]);
    assert_eq!(cursor(&t), (3, 1));
    assert!(t.cursor().pending_wrap);
    t.advance(b"i");
    assert_eq!(wrapped_screen(&t), ["abcd+", "efgh+", "i"]);
}

#[test]
fn narrowing_pending_wrap_moves_cursor_after_the_char() {
    let mut t = term(5, 3, b"abcde");
    t.resize(size(3, 3));
    assert_eq!(wrapped_screen(&t), ["abc+", "de", ""]);
    assert_eq!(cursor(&t), (2, 1));
    assert!(!t.cursor().pending_wrap);
    t.advance(b"f");
    assert_eq!(wrapped_screen(&t), ["abc+", "def", ""]);
}

#[test]
fn wide_chars_are_never_split() {
    let t = resized(10, 4, "a漢字b".as_bytes(), 2, 4);
    assert_eq!(wrapped_screen(&t), ["a+", "漢+", "字+", "b"]);
    let row0 = t.grid().screen_row(0).unwrap();
    assert!(
        row0.cells()[1]
            .flags
            .contains(CellFlags::LEADING_WIDE_SPACER)
    );
    assert!(cell(&t, 0, 1).flags.contains(CellFlags::WIDE));
    assert!(cell(&t, 1, 1).flags.contains(CellFlags::WIDE_SPACER));
}

#[test]
fn leading_wide_spacer_disappears_when_rejoined() {
    let t = term(5, 3, "abcd漢x".as_bytes());
    assert_eq!(wrapped_screen(&t), ["abcd+", "漢x", ""]);
    let mut t = t;
    t.resize(size(8, 3));
    check_invariants(&t);
    assert_eq!(wrapped_screen(&t), ["abcd漢x", "", ""]);
    assert!(cell(&t, 4, 0).flags.contains(CellFlags::WIDE));
    assert!(
        !cell(&t, 3, 0)
            .flags
            .contains(CellFlags::LEADING_WIDE_SPACER)
    );
    assert_eq!(cursor(&t), (7, 0));
}

#[test]
fn wide_char_in_one_column_grid_does_not_panic() {
    // The terminal keeps at least two columns; the grid copes with less.
    let t = resized(6, 3, "漢字".as_bytes(), 1, 3);
    assert_eq!(t.cols(), 2);
    assert_eq!(wrapped_screen(&t), ["漢+", "字+", ""]);
    assert_eq!(cursor(&t), (0, 2));
}

#[test]
fn grapheme_clusters_move_as_one_cell() {
    let t = resized(10, 3, "ab e\u{301}👨\u{200D}👩".as_bytes(), 4, 3);
    assert_eq!(wrapped_screen(&t), ["ab e\u{301}+", "👨\u{200D}👩", ""]);
    assert!(cell(&t, 0, 1).flags.contains(CellFlags::WIDE));
}

#[test]
fn attributes_and_background_survive_reflow() {
    let t = resized(10, 3, b"ab\x1b[41mcd\x1b[0m", 3, 3);
    assert_eq!(wrapped_screen(&t), ["abc+", "d", ""]);
    assert_eq!(cell(&t, 2, 0).bg, cell(&t, 0, 1).bg);
    assert_ne!(cell(&t, 2, 0).bg, cell(&t, 1, 0).bg);
}

#[test]
fn trailing_background_cells_count_as_text() {
    // An erase with a coloured background is visible, so it is kept.
    let t = resized(8, 3, b"ab\x1b[44m\x1b[K\x1b[0m", 4, 3);
    assert_eq!(wrapped_screen(&t), ["ab  +", "    ", ""]);
    assert_ne!(cell(&t, 3, 1).bg, cell(&t, 0, 0).bg);
}

#[test]
fn history_is_reflowed_too() {
    let t = resized(6, 2, b"abcdefghi\r\n1\r\n2\r\n3", 3, 2);
    assert_eq!(history(&t), ["abc", "def", "ghi", "1"]);
    assert!(t.primary_grid().line(0).unwrap().is_wrapped());
    assert_eq!(screen(&t), ["2", "3"]);
    let mut t = t;
    t.resize(size(9, 2));
    assert_eq!(history(&t), ["abcdefghi", "1"]);
    assert_eq!(screen(&t), ["2", "3"]);
}

#[test]
fn line_wrapped_across_the_screen_top() {
    // `abcdef` wraps at 3 columns and its first row is in history.
    let mut t = term(3, 2, b"abcdef");
    assert_eq!(history(&t), Vec::<String>::new());
    t.advance(b"\r\nx");
    assert_eq!(history(&t), ["abc"]);
    assert_eq!(wrapped_screen(&t), ["def", "x"]);
    t.resize(size(6, 2));
    assert_eq!(history(&t), Vec::<String>::new());
    assert_eq!(wrapped_screen(&t), ["abcdef", "x"]);
}

#[test]
fn reflow_respects_scrollback_limit() {
    let config = TermConfig {
        scrollback_lines: 2,
        ..TermConfig::default()
    };
    let mut t = new_term_with(10, 2, config);
    t.advance(b"abcdefghij\r\nk");
    t.resize(size(2, 2));
    check_invariants(&t);
    assert_eq!(history(&t), ["ef", "gh"]);
    assert_eq!(screen(&t), ["ij", "k"]);
    assert_eq!(t.primary_grid().dropped_lines(), 2);
}

#[test]
fn reflow_with_rows_change_at_once() {
    let t = resized(4, 4, b"abcdefgh\r\nij", 8, 2);
    assert_eq!(wrapped_screen(&t), ["abcdefgh", "ij"]);
    assert_eq!(cursor(&t), (2, 1));
    let t = resized(8, 2, b"abcdefgh\r\nij", 4, 4);
    assert_eq!(wrapped_screen(&t), ["abcd+", "efgh", "ij", ""]);
    assert_eq!(cursor(&t), (2, 2));
}

// ----- height changes ---------------------------------------------------------------

#[test]
fn shrinking_pushes_top_lines_into_scrollback() {
    let t = resized(5, 4, b"a\r\nb\r\nc\r\nd", 5, 2);
    assert_eq!(history(&t), ["a", "b"]);
    assert_eq!(screen(&t), ["c", "d"]);
    assert_eq!(cursor(&t), (1, 1));
}

#[test]
fn shrinking_drops_blank_rows_below_the_cursor_first() {
    let t = resized(5, 5, b"a\r\nb", 5, 2);
    assert!(history(&t).is_empty());
    assert_eq!(screen(&t), ["a", "b"]);
    assert_eq!(cursor(&t), (1, 1));
    let t = resized(5, 5, b"a\r\nb", 5, 3);
    assert_eq!(screen(&t), ["a", "b", ""]);
}

#[test]
fn shrinking_keeps_the_cursor_visible() {
    // Content below the cursor: the top goes to history.
    let t = resized(5, 4, b"a\r\nb\r\nc\r\nd\x1b[3H", 5, 2);
    assert_eq!(history(&t), ["a", "b"]);
    assert_eq!(screen(&t), ["c", "d"]);
    assert_eq!(cursor(&t), (0, 0));
    // Cursor near the top with more content below than fits.
    let t = resized(5, 4, b"a\r\nb\r\nc\r\nd\x1b[1H", 5, 2);
    assert_eq!(screen(&t), ["a", "b"]);
    assert_eq!(cursor(&t), (0, 0));
}

#[test]
fn growing_pulls_lines_back_from_scrollback() {
    let mut t = term(5, 2, b"a\r\nb\r\nc\r\nd");
    assert_eq!(history(&t), ["a", "b"]);
    t.resize(size(5, 3));
    assert_eq!(history(&t), ["a"]);
    assert_eq!(screen(&t), ["b", "c", "d"]);
    assert_eq!(cursor(&t), (1, 2));
    t.resize(size(5, 6));
    assert!(history(&t).is_empty());
    assert_eq!(screen(&t), ["a", "b", "c", "d", "", ""]);
    assert_eq!(cursor(&t), (1, 3));
}

#[test]
fn growing_after_clear_adds_rows_at_the_bottom() {
    let mut t = term(5, 2, b"a\r\nb\r\nc\x1b[H\x1b[2Jx");
    let hist = history(&t);
    t.resize(size(5, 4));
    assert_eq!(history(&t), hist, "history stays where it is");
    assert_eq!(screen(&t), ["x", "", "", ""]);
    assert_eq!(cursor(&t), (1, 0));
}

#[test]
fn shrink_and_grow_round_trip() {
    let input = b"1\r\n2\r\n3\r\n4\r\n5\r\n$ ";
    let before = term(5, 6, input);
    let mut t = term(5, 6, input);
    t.resize(size(5, 2));
    assert_eq!(screen(&t), ["5", "$"]);
    t.resize(size(5, 6));
    assert_eq!(screen(&t), screen(&before));
    assert_eq!(cursor(&t), cursor(&before));
}

#[test]
fn absolute_line_indices_follow_text_on_height_change() {
    let mut t = term(5, 4, b"a\r\nb\r\nc\r\nd");
    let line_of_c = t.grid().screen_top_line() + 2;
    t.resize(size(5, 2));
    assert_eq!(t.grid().line(line_of_c).unwrap().text(), "c");
    t.resize(size(5, 5));
    assert_eq!(t.grid().line(line_of_c).unwrap().text(), "c");
}

#[test]
fn shrinking_without_scrollback_drops_lines() {
    let config = TermConfig {
        scrollback_lines: 0,
        ..TermConfig::default()
    };
    let mut t = new_term_with(5, 4, config);
    t.advance(b"a\r\nb\r\nc\r\nd");
    t.resize(size(5, 2));
    check_invariants(&t);
    assert_eq!(screen(&t), ["c", "d"]);
    assert_eq!(t.grid().dropped_lines(), 2);
    assert_eq!(t.grid().screen_top_line(), 2);
}

// ----- viewport -----------------------------------------------------------------------

#[test]
fn scrolled_viewport_stays_on_the_same_text() {
    let mut t = term(6, 3, b"0\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7");
    t.scroll_display(Scroll::Delta(3));
    let top = t.grid().viewport().next().map(|(_, r)| r.text());
    assert_eq!(top.as_deref(), Some("2"));
    t.resize(size(3, 4));
    check_invariants(&t);
    let top = t.grid().viewport().next().map(|(_, r)| r.text());
    assert_eq!(top.as_deref(), Some("2"));
    t.resize(size(3, 2));
    let top = t.grid().viewport().next().map(|(_, r)| r.text());
    assert_eq!(top.as_deref(), Some("2"));
}

#[test]
fn live_viewport_stays_live() {
    let mut t = term(6, 3, b"0\r\n1\r\n2\r\n3\r\n4");
    t.resize(size(3, 2));
    assert_eq!(t.display_offset(), 0);
}

// ----- alternate screen ---------------------------------------------------------------

#[test]
fn alternate_screen_truncates_instead_of_reflowing() {
    let mut t = term(8, 3, b"\x1b[?1049habcdefgh\r\nxy");
    t.resize(size(4, 3));
    check_invariants(&t);
    assert_eq!(screen(&t), ["abcd", "xy", ""]);
    t.resize(size(8, 3));
    assert_eq!(screen(&t), ["abcd", "xy", ""], "cut text is gone");
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn alternate_screen_soft_wraps_are_dropped() {
    let mut t = term(4, 3, b"\x1b[?1049habcdef");
    assert!(t.grid().screen_row(0).unwrap().is_wrapped());
    t.resize(size(8, 3));
    assert_eq!(screen(&t), ["abcd", "ef", ""]);
    assert!(!t.grid().screen_row(0).unwrap().is_wrapped());
}

#[test]
fn alternate_screen_shrink_drops_rows_below_cursor_first() {
    let mut t = term(4, 4, b"\x1b[?1049ha\r\nb\r\nc\r\nd\x1b[2H");
    t.resize(size(4, 2));
    check_invariants(&t);
    assert_eq!(screen(&t), ["a", "b"]);
    assert_eq!(cursor(&t), (0, 1));
    assert_eq!(t.grid().history_len(), 0);
    t.resize(size(4, 4));
    assert_eq!(screen(&t), ["a", "b", "", ""]);
}

#[test]
fn alternate_screen_shrink_drops_top_rows_when_needed() {
    let mut t = term(4, 4, b"\x1b[?1049ha\r\nb\r\nc\r\nd");
    t.resize(size(4, 2));
    check_invariants(&t);
    assert_eq!(screen(&t), ["c", "d"]);
    assert_eq!(cursor(&t), (1, 1));
    assert_eq!(t.grid().history_len(), 0, "alternate screen has no history");
}

#[test]
fn alternate_screen_pending_wrap_on_widen() {
    let mut t = term(4, 2, b"\x1b[?1049habcd");
    assert!(t.cursor().pending_wrap);
    t.resize(size(6, 2));
    assert_eq!(cursor(&t), (4, 0));
    assert!(!t.cursor().pending_wrap);
    t.resize(size(3, 2));
    assert_eq!(cursor(&t), (2, 0));
}

#[test]
fn primary_reflows_while_alternate_screen_is_active() {
    let mut t = term(10, 3, b"abcdefghij\r\n$ ");
    t.advance(b"\x1b[?1049hvim");
    t.resize(size(5, 3));
    check_invariants(&t);
    assert_eq!(screen(&t), ["", "  vim", ""]);
    t.advance(b"\x1b[?1049l");
    assert_eq!(wrapped_screen(&t), ["abcde+", "fghij", "$"]);
    assert_eq!(cursor(&t), (2, 2), "saved cursor followed the reflow");
    t.advance(b"x");
    assert_eq!(screen(&t), ["abcde", "fghij", "$ x"]);
}

#[test]
fn saved_cursor_is_clamped() {
    let mut t = term(10, 5, b"\x1b[5;9H\x1b7");
    t.resize(size(4, 2));
    t.advance(b"\x1b8");
    assert_eq!(cursor(&t), (3, 1));
}

// ----- state that follows the size ------------------------------------------------------

#[test]
fn scroll_region_and_margins_are_reset() {
    let mut t = term(10, 6, b"\x1b[2;4r\x1b[?69h\x1b[3;6s");
    t.resize(size(8, 5));
    // A line feed at the bottom row now scrolls the whole screen.
    t.advance(b"\x1b[5;1Hx\n");
    assert_eq!(history(&t), [""]);
    assert_eq!(screen(&t), ["", "", "", "x", ""]);
    // Printing wraps at the full width again.
    t.advance(b"\r12345678");
    assert_eq!(cursor(&t), (7, 4));
}

#[test]
fn tab_stops_follow_the_width() {
    let mut t = term(10, 2, b"\x1b[3g\x1b[4G\x1bH\r");
    t.resize(size(30, 2));
    t.advance(b"\t");
    assert_eq!(cursor(&t), (3, 0), "custom stop kept");
    t.advance(b"\t");
    assert_eq!(cursor(&t), (16, 0), "new columns get default stops");
    t.advance(b"\t\t");
    assert_eq!(cursor(&t), (29, 0));
}

#[test]
fn in_band_resize_report() {
    let mut t = term(80, 24, b"\x1b[?2048h");
    t.drain_events().for_each(drop);
    t.resize(size(100, 30));
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(replies(&events), "\x1b[48;30;100;600;1000t");

    // Cell pixel size changes are reported too, without touching the grid.
    let generation = t.grid().screen_row(0).unwrap().generation();
    let mut s = size(100, 30);
    s.cell_width = 12;
    t.resize(s);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(replies(&events), "\x1b[48;30;100;600;1200t");
    assert_eq!(t.grid().screen_row(0).unwrap().generation(), generation);
}

#[test]
fn no_report_without_mode_2048() {
    let mut t = term(80, 24, b"");
    t.resize(size(100, 30));
    assert!(!t.has_events());
}

#[test]
fn same_size_is_a_no_op() {
    let mut t = term(10, 3, b"abc");
    let epoch = t.damage_epoch();
    let generation = t.generation();
    t.resize(size(10, 3));
    assert_eq!(t.damage_epoch(), epoch);
    assert_eq!(t.generation(), generation);
}

#[test]
fn resize_forces_full_redraw() {
    let mut t = term(10, 3, b"abc");
    let epoch = t.damage_epoch();
    t.resize(size(12, 3));
    assert_ne!(t.damage_epoch(), epoch);
}

#[test]
fn tiny_sizes_are_clamped() {
    let mut t = term(10, 3, "abc漢".as_bytes());
    t.resize(size(0, 0));
    check_invariants(&t);
    assert_eq!((t.cols(), t.rows()), (2, 1));
    t.resize(size(10, 3));
    check_invariants(&t);
}

#[test]
fn soft_wrap_at_bottom_row_outside_region_does_not_break_reflow() {
    // Wrapping on the last row below a scroll region overwrites that row
    // (no scrolling), leaving a wrapped last row with nothing after it.
    let mut t = term(4, 4, b"\x1b[1;2r\x1b[4;1Habcdef");
    assert!(t.grid().screen_row(3).unwrap().is_wrapped());
    t.resize(size(8, 4));
    check_invariants(&t);
    t.resize(size(3, 2));
    check_invariants(&t);
}

#[test]
fn wrapped_row_flags_other_than_wrap_are_kept() {
    let mut t = term(4, 3, b"abcdefg");
    t.resize(size(8, 3));
    let row = t.grid().screen_row(0).unwrap();
    assert_eq!(row.flags(), RowFlags::empty());
}

// ----- robustness -----------------------------------------------------------------------

/// xorshift64
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const PIECES: &[&str] = &[
    "a",
    "hello world ",
    "漢字",
    "👍",
    "e\u{301}",
    "👨\u{200D}👩\u{200D}👧",
    "❤\u{FE0F}",
    "\r\n",
    "\n",
    "\r",
    "\t",
    "\x08",
    "\x1b[H",
    "\x1b[5;3H",
    "\x1b[2J",
    "\x1b[K",
    "\x1b[2;5r",
    "\x1b[r",
    "\x1b[3L",
    "\x1b[2M",
    "\x1b[4@",
    "\x1b[3P",
    "\x1b[41m",
    "\x1b[0m",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?47h",
    "\x1b[?47l",
    "\x1b[?7l",
    "\x1b[?7h",
    "\x1b[?69h\x1b[2;6s",
    "\x1b[?69l",
    "\x1b7",
    "\x1b8",
    "\x1bM",
    "\x1b[3S",
    "\x1b[2T",
];

#[test]
fn random_output_and_resizes_keep_invariants() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for _ in 0..40 {
        let config = TermConfig {
            scrollback_lines: rng.below(30) as usize,
            ..TermConfig::default()
        };
        let mut t = new_term_with(1 + rng.below(20) as u16, 1 + rng.below(10) as u16, config);
        for _ in 0..60 {
            if rng.below(4) == 0 {
                let cols = rng.below(25) as u16;
                let rows = rng.below(12) as u16;
                t.resize(size(cols, rows));
                check_invariants(&t);
                if rng.below(3) == 0 {
                    let delta = rng.below(10) as isize - 3;
                    t.scroll_display(Scroll::Delta(delta));
                }
            } else {
                for _ in 0..1 + rng.below(8) {
                    let piece = PIECES[rng.below(PIECES.len() as u64) as usize];
                    t.advance(piece.as_bytes());
                }
                check_invariants(&t);
            }
        }
    }
}

/// The logical lines of the primary screen and its history: soft-wrapped
/// rows joined, trailing blanks and trailing empty lines dropped.
fn logical_lines(t: &Terminal) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for (_, row) in t.primary_grid().lines() {
        if row.is_wrapped() {
            for cell in row.cells() {
                cell.push_text(&mut line);
            }
        } else {
            line.push_str(&row.text());
            out.push(line.trim_end().to_owned());
            line.clear();
        }
    }
    if !line.is_empty() {
        out.push(line.trim_end().to_owned());
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

#[test]
fn random_text_survives_width_changes() {
    const WORDS: &[&str] = &[
        "a",
        "bb",
        "ccc ",
        "  ",
        "漢字",
        "👍",
        "e\u{301}",
        "xyz-0123456789",
    ];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..30 {
        let mut input = String::new();
        for _ in 0..rng.below(60) {
            if rng.below(6) == 0 {
                input.push_str("\r\n");
            } else {
                input.push_str(WORDS[rng.below(WORDS.len() as u64) as usize]);
            }
        }
        let cols = 2 + rng.below(30) as u16;
        let mut t = term(cols, 5, input.as_bytes());
        let expected = logical_lines(&t);
        for _ in 0..6 {
            t.resize(size(2 + rng.below(30) as u16, 5));
            check_invariants(&t);
            assert_eq!(logical_lines(&t), expected, "input {input:?}");
        }
    }
}
