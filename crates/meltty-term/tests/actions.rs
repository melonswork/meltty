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
