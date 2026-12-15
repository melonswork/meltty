//! What the user does to a terminal through the application rather than
//! through escape sequences: clearing the scrollback, reloading the
//! configuration.

mod common;

use common::*;
use meltty_term::{Point, SelectionType, Side, TermConfig, Terminal};

fn p(line: u64, col: usize) -> Point {
    Point::new(line, col)
}

/// Lines "1" to "n" on a `rows`-row terminal, cursor after the last.
fn numbered(rows: u16, n: usize) -> Terminal {
    let lines: Vec<String> = (1..=n).map(|i| i.to_string()).collect();
    term(10, rows, lines.join("\r\n").as_bytes())
}

// ----- clear_scrollback --------------------------------------------------------------------

#[test]
fn clear_scrollback_drops_history_only() {
    let mut t = numbered(2, 5);
    t.clear_scrollback();
    assert!(history(&t).is_empty());
    assert_eq!(screen(&t), ["4", "5"]);
    assert_eq!(cursor(&t), (1, 1));
}

#[test]
fn clear_scrollback_drops_a_selection_in_the_history() {
    let mut t = numbered(2, 5);
    t.select(SelectionType::Simple, p(0, 0), p(1, 0));
    t.clear_scrollback();
    assert_eq!(t.selection(), None);
}

#[test]
fn clear_scrollback_keeps_a_selection_on_the_screen() {
    let mut t = numbered(2, 5);
    t.select(SelectionType::Simple, p(3, 0), p(4, 0));
    t.clear_scrollback();
    assert_eq!(t.selection_text().as_deref(), Some("4\n5"));
}

// ----- clear_above_cursor ----------------------------------------------------------------------

#[test]
fn clear_above_cursor_keeps_the_cursor_line_at_the_top() {
    let mut t = numbered(4, 6);
    assert_eq!(history(&t), ["1", "2"]);
    t.clear_above_cursor();
    assert!(history(&t).is_empty());
    assert_eq!(screen(&t), ["6", "", "", ""]);
    assert_eq!(cursor(&t), (1, 0));
    check_invariants(&t);
}

#[test]
fn clear_above_cursor_keeps_the_lines_below_the_cursor() {
    let mut t = term(10, 4, b"a\r\nb\r\nc\r\nd\x1b[3;2H");
    t.clear_above_cursor();
    assert_eq!(screen(&t), ["c", "d", "", ""]);
    assert_eq!(cursor(&t), (1, 0));
}

#[test]
fn clear_above_cursor_keeps_line_numbers() {
    let mut t = numbered(4, 6);
    let line = t.grid().screen_top_line() + 3;
    t.clear_above_cursor();
    assert_eq!(t.grid().screen_top_line(), line);
    assert_eq!(t.grid().line(line).unwrap().text(), "6");
    assert_eq!(t.grid().first_line(), line);
}

#[test]
fn clear_above_cursor_on_the_top_row_clears_the_history() {
    let mut t = term(10, 3, b"1\r\n2\r\n3\r\n4\x1b[H");
    t.clear_above_cursor();
    assert!(history(&t).is_empty());
    assert_eq!(screen(&t), ["2", "3", "4"]);
    assert_eq!(cursor(&t), (0, 0));
}

#[test]
fn clear_above_cursor_then_output_continues_below() {
    let mut t = numbered(4, 6);
    t.clear_above_cursor();
    t.advance(b"\r\nnext");
    assert_eq!(screen(&t), ["6", "next", "", ""]);
}

#[test]
fn clear_above_cursor_keeps_a_whole_marked_prompt() {
    // A two-line prompt: the cursor is on its second line.
    let mut t = term(
        20,
        5,
        b"old\r\noutput\r\n\x1b]133;A\x07~/src main\r\n> \x1b]133;B\x07ls",
    );
    t.clear_above_cursor();
    assert_eq!(screen(&t), ["~/src main", "> ls", "", "", ""]);
    assert_eq!(cursor(&t), (4, 1));
    assert_eq!(t.prev_prompt(u64::MAX), Some(t.grid().screen_top_line()));
}

#[test]
fn clear_above_cursor_while_a_command_runs_keeps_the_cursor_line() {
    let mut t = term(
        20,
        5,
        b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07step 1\r\nstep 2",
    );
    t.clear_above_cursor();
    assert_eq!(screen(&t), ["step 2", "", "", "", ""]);
}

#[test]
fn clear_above_cursor_adjusts_the_saved_cursor() {
    // Saved on "d", the cursor on "c".
    let mut t = term(10, 4, b"a\r\nb\r\nc\r\nd\x1b[4;2H\x1b7\x1b[3;1H");
    t.clear_above_cursor();
    t.advance(b"\x1b8X");
    assert_eq!(screen(&t), ["c", "dX", "", ""]);
}

#[test]
fn clear_above_cursor_on_the_alternate_screen_leaves_it_alone() {
    let mut t = numbered(3, 6);
    t.advance(b"\x1b[?1049h\x1b[Hfull\r\nscreen\r\napp");
    t.clear_above_cursor();
    assert_eq!(screen(&t), ["full", "screen", "app"]);
    assert_eq!(cursor(&t), (3, 2));
    assert_eq!(t.primary_grid().history_len(), 0);
    t.advance(b"\x1b[?1049l");
    assert_eq!(screen(&t), ["4", "5", "6"]);
}

#[test]
fn clear_above_cursor_keeps_a_selection_on_kept_lines() {
    let mut t = term(10, 4, b"a\r\nb\r\nc\r\nd\x1b[3;1H");
    t.select(SelectionType::Simple, p(2, 0), p(3, 0));
    t.clear_above_cursor();
    assert_eq!(t.selection_text().as_deref(), Some("c\nd"));
}

#[test]
fn clear_above_cursor_drops_a_selection_in_the_cleared_part() {
    let mut t = term(10, 4, b"a\r\nb\r\nc\r\nd");
    t.select(SelectionType::Simple, p(0, 0), p(1, 0));
    t.clear_above_cursor();
    assert_eq!(t.selection(), None);
}

#[test]
fn clear_above_cursor_redraws_everything() {
    let mut t = numbered(4, 6);
    let epoch = t.damage_epoch();
    t.clear_above_cursor();
    assert_ne!(t.damage_epoch(), epoch);
}

// ----- set_config ------------------------------------------------------------------------------

#[test]
fn shorter_scrollback_drops_the_oldest_lines_and_their_selection() {
    let mut t = numbered(2, 6);
    t.select(SelectionType::Simple, p(0, 0), p(0, 0));
    t.set_config(TermConfig {
        scrollback_lines: 2,
        ..TermConfig::default()
    });
    assert_eq!(history(&t), ["3", "4"]);
    assert_eq!(t.selection(), None);
}

#[test]
fn shorter_scrollback_keeps_a_selection_on_kept_lines() {
    let mut t = numbered(2, 6);
    t.select(SelectionType::Simple, p(3, 0), p(4, 0));
    t.set_config(TermConfig {
        scrollback_lines: 2,
        ..TermConfig::default()
    });
    assert_eq!(t.selection_text().as_deref(), Some("4\n5"));
}

#[test]
fn new_word_separators_apply_to_the_selection() {
    let mut t = term(30, 2, b"path/to/file.txt");
    t.start_selection(SelectionType::Semantic, p(0, 6), Side::Left);
    assert_eq!(t.selection_text().as_deref(), Some("path/to/file.txt"));
    t.set_config(TermConfig {
        word_separators: format!("{}/", TermConfig::DEFAULT_WORD_SEPARATORS),
        ..TermConfig::default()
    });
    assert_eq!(t.selection_text().as_deref(), Some("to"));
}
