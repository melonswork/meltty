//! Regex search over the screen and scrollback.

mod common;

use common::*;
use meltty_term::{Direction, Match, Point, RegexSearch, SearchJob, SearchStep, Terminal};

fn p(line: u64, col: usize) -> Point {
    Point::new(line, col)
}

fn m(start: Point, end: Point) -> Match {
    Match { start, end }
}

fn re(pattern: &str) -> RegexSearch {
    RegexSearch::new(pattern).unwrap()
}

const END: Point = Point::new(u64::MAX, 0);

#[test]
fn finds_the_most_recent_match_backwards_from_the_end() {
    let t = term(20, 4, b"foo 1\r\nbar\r\nfoo 2");
    assert_eq!(
        t.search(&re("foo \\d"), END, Direction::Backward),
        Some(m(p(2, 0), p(2, 4)))
    );
}

#[test]
fn forward_and_backward_from_a_point() {
    let t = term(20, 5, b"a1 a2\r\na3\r\na4");
    let r = re("a\\d");
    assert_eq!(
        t.search(&r, p(0, 0), Direction::Forward),
        Some(m(p(0, 3), p(0, 4))),
        "strictly after the origin"
    );
    assert_eq!(
        t.search(&r, p(0, 3), Direction::Forward),
        Some(m(p(1, 0), p(1, 1)))
    );
    assert_eq!(
        t.search(&r, p(1, 0), Direction::Backward),
        Some(m(p(0, 3), p(0, 4))),
        "strictly before the origin"
    );
}

#[test]
fn search_wraps_around() {
    let t = term(20, 5, b"x1\r\nx2\r\nx3");
    let r = re("x\\d");
    assert_eq!(
        t.search(&r, p(2, 0), Direction::Forward),
        Some(m(p(0, 0), p(0, 1)))
    );
    assert_eq!(
        t.search(&r, p(0, 0), Direction::Backward),
        Some(m(p(2, 0), p(2, 1)))
    );
}

#[test]
fn a_single_match_is_found_again_from_itself() {
    let t = term(20, 4, b"only one here");
    let r = re("one");
    let found = Some(m(p(0, 5), p(0, 7)));
    assert_eq!(t.search(&r, p(0, 5), Direction::Forward), found);
    assert_eq!(t.search(&r, p(0, 5), Direction::Backward), found);
}

#[test]
fn no_match() {
    let t = term(20, 4, b"hello");
    assert_eq!(t.search(&re("xyz"), END, Direction::Backward), None);
    assert_eq!(t.search(&re("xyz"), p(0, 0), Direction::Forward), None);
}

#[test]
fn searches_the_scrollback() {
    let mut t = new_term(10, 3);
    t.advance(b"needle\r\n");
    for i in 0..50 {
        t.advance(format!("line {i}\r\n").as_bytes());
    }
    assert!(t.grid().history_len() > 40);
    assert_eq!(
        t.search(&re("needle"), END, Direction::Backward),
        Some(m(p(0, 0), p(0, 5)))
    );
}

#[test]
fn matches_span_soft_wraps() {
    let t = term(5, 4, b"xxhello world");
    // "xxhel" / "lo wo" / "rld"
    assert_eq!(
        t.search(&re("hello world"), END, Direction::Backward),
        Some(m(p(0, 2), p(2, 2)))
    );
}

#[test]
fn matches_do_not_span_hard_line_breaks() {
    let t = term(20, 4, b"hello\r\nworld");
    assert_eq!(
        t.search(&re("hello\\s*world"), END, Direction::Backward),
        None
    );
}

#[test]
fn anchors_match_logical_lines() {
    let t = term(5, 4, b"abcdefgh\r\nxyz");
    assert_eq!(
        t.search(&re("^abcdefgh$"), END, Direction::Backward),
        Some(m(p(0, 0), p(1, 2)))
    );
    assert_eq!(t.search(&re("^efgh"), END, Direction::Backward), None);
}

#[test]
fn trailing_blanks_are_not_searched() {
    let t = term(20, 4, b"word");
    assert_eq!(t.search(&re("word "), END, Direction::Backward), None);
    assert_eq!(
        t.search(&re("word$"), END, Direction::Backward),
        Some(m(p(0, 0), p(0, 3)))
    );
}

#[test]
fn smart_case_search() {
    let t = term(20, 4, b"Error error ERROR");
    assert_eq!(
        t.search(&re("error"), p(0, 0), Direction::Forward),
        Some(m(p(0, 6), p(0, 10))),
        "case-insensitive: the next one after the origin"
    );
    assert_eq!(
        t.search(&re("ERROR"), END, Direction::Backward),
        Some(m(p(0, 12), p(0, 16)))
    );
    assert_eq!(
        t.search(&re("Error"), p(0, 1), Direction::Forward),
        Some(m(p(0, 0), p(0, 4))),
        "only the exact case, found after wrapping"
    );
}

#[test]
fn wide_characters_map_to_their_cells() {
    let t = term(20, 4, "a漢字b".as_bytes());
    assert_eq!(
        t.search(&re("漢字"), END, Direction::Backward),
        Some(m(p(0, 1), p(0, 4)))
    );
    assert_eq!(
        t.search(&re("字b"), END, Direction::Backward),
        Some(m(p(0, 3), p(0, 5)))
    );
}

#[test]
fn wide_characters_across_wraps() {
    let t = term(5, 4, "abcd漢x".as_bytes());
    assert_eq!(
        t.search(&re("d漢x"), END, Direction::Backward),
        Some(m(p(0, 3), p(1, 2)))
    );
}

#[test]
fn grapheme_clusters_are_searchable() {
    let t = term(20, 4, "cafe\u{301} ok".as_bytes());
    assert_eq!(
        t.search(&re("cafe\u{301}"), END, Direction::Backward),
        Some(m(p(0, 0), p(0, 3)))
    );
}

#[test]
fn empty_matches_are_skipped() {
    let t = term(20, 4, b"aaa b");
    assert_eq!(
        t.search(&re("b*"), END, Direction::Backward),
        Some(m(p(0, 4), p(0, 4)))
    );
}

#[test]
fn search_on_the_alternate_screen() {
    let t = term(20, 4, b"primary\x1b[?1049h\x1b[Halt text");
    assert_eq!(t.search(&re("primary"), END, Direction::Backward), None);
    assert_eq!(
        t.search(&re("alt"), END, Direction::Backward),
        Some(m(p(0, 0), p(0, 2)))
    );
}

#[test]
fn incremental_search_is_bounded() {
    let mut t = new_term(10, 3);
    t.advance(b"needle\r\n");
    for i in 0..500 {
        t.advance(format!("{i}\r\n").as_bytes());
    }
    let r = re("needle");
    let mut job = SearchJob::new(END, Direction::Backward);
    let mut steps = 0;
    let found = loop {
        steps += 1;
        match t.search_step(&r, &mut job, 50) {
            SearchStep::Pending => continue,
            SearchStep::Found(found) => break Some(found),
            SearchStep::NotFound => break None,
        }
    };
    assert_eq!(found, Some(m(p(0, 0), p(0, 5))));
    assert!(steps >= 10, "{steps} steps of 50 rows for ~500 rows");
    assert_eq!(
        t.search_step(&r, &mut job, 50),
        SearchStep::NotFound,
        "a job finds one match"
    );
}

#[test]
fn incremental_search_reports_not_found_after_a_full_cycle() {
    let mut t = new_term(10, 3);
    for i in 0..100 {
        t.advance(format!("{i}\r\n").as_bytes());
    }
    let r = re("nope");
    for direction in [Direction::Forward, Direction::Backward] {
        let mut job = SearchJob::new(p(50, 0), direction);
        let mut steps = 0;
        loop {
            steps += 1;
            assert!(steps < 1000, "the search must end");
            match t.search_step(&r, &mut job, 7) {
                SearchStep::Pending => {}
                SearchStep::NotFound => break,
                SearchStep::Found(found) => panic!("found {found:?}"),
            }
        }
    }
}

#[test]
fn search_survives_lines_dropping_between_steps() {
    let mut t = new_term_with(
        10,
        3,
        meltty_term::TermConfig {
            scrollback_lines: 20,
            ..Default::default()
        },
    );
    for i in 0..30 {
        t.advance(format!("{i}\r\n").as_bytes());
    }
    let r = re("nope");
    let mut job = SearchJob::new(END, Direction::Backward);
    assert_eq!(t.search_step(&r, &mut job, 3), SearchStep::Pending);
    for i in 0..100 {
        t.advance(format!("{i}\r\n").as_bytes());
    }
    let mut steps = 0;
    while t.search_step(&r, &mut job, 3) == SearchStep::Pending {
        steps += 1;
        assert!(steps < 100);
    }
}

#[test]
fn long_logical_lines_are_searched_in_chunks() {
    let mut t = new_term(10, 3);
    // 2000 rows of one logical line with a needle at the end.
    t.advance(&vec![b'x'; 20_000]);
    t.advance(b"needle");
    let found = t.search(&re("needle"), END, Direction::Backward).unwrap();
    assert_eq!(t.text_between(found.start, found.end), "needle");
}

#[test]
fn visible_matches_in_the_viewport() {
    let mut t = new_term(10, 3);
    t.advance(b"ab ab\r\nxx\r\nab\r\nab\r\nab ab");
    let r = re("ab");
    let top = t.grid().screen_top_line();
    let matches = t.visible_matches(&r);
    assert_eq!(
        matches,
        [
            m(p(top, 0), p(top, 1)),
            m(p(top + 1, 0), p(top + 1, 1)),
            m(p(top + 2, 0), p(top + 2, 1)),
            m(p(top + 2, 3), p(top + 2, 4)),
        ]
    );
    t.scroll_display(meltty_term::Scroll::Top);
    let matches = t.visible_matches(&r);
    assert_eq!(matches.first(), Some(&m(p(0, 0), p(0, 1))));
    assert!(matches.iter().all(|x| x.start.line < 3));
}

#[test]
fn visible_matches_include_ones_starting_above_the_viewport() {
    let mut t = new_term(5, 2);
    t.advance(b"\r\n\r\nxxhello world");
    // "xxhel" / "lo wo" / "rld": the screen shows the last two rows.
    let matches = t.visible_matches(&re("hello world"));
    assert_eq!(matches.len(), 1);
    assert!(matches[0].start.line < t.grid().screen_top_line());
}

#[test]
fn visible_matches_are_capped() {
    let mut t = new_term(200, 100);
    t.advance(&vec![b'x'; 200 * 99]);
    assert_eq!(t.visible_matches(&re(".")).len(), 10_000);
}

#[test]
fn matches_select_their_text() {
    let mut t: Terminal = term(20, 4, b"say hello");
    let found = t.search(&re("hello"), END, Direction::Backward).unwrap();
    t.select(meltty_term::SelectionType::Simple, found.start, found.end);
    assert_eq!(t.selection_text().as_deref(), Some("hello"));
    assert!(found.contains(p(0, 4)));
    assert_eq!(found.columns(0, 20), Some(4..9));
}

// ----- matches found earlier ----------------------------------------------------------------

#[test]
fn a_match_found_earlier_is_one_with_its_context() {
    let t = term(20, 4, b"needle dle\r\nx");
    let r = re(r"\Bdle");
    let found = t.search(&r, END, Direction::Backward).unwrap();
    assert_eq!(t.text_between(found.start, found.end), "dle");
    assert_eq!(
        found,
        m(p(0, 3), p(0, 5)),
        "inside needle, not the word dle"
    );
    assert!(t.is_match(&r, found), "the text alone would not match");
    assert!(!t.is_match(&r, m(p(0, 7), p(0, 9))), "the word dle");
    assert!(!t.is_match(&r, m(p(0, 3), p(0, 4))), "part of the match");
    assert!(!t.is_match(&r, m(p(0, 5), p(0, 3))), "backwards");
}

#[test]
fn a_match_across_a_wrap_or_ending_in_a_blank_is_one() {
    // "xa " wraps to "bcd": the blank ends the first row.
    let t = term(3, 4, b"xa bcd");
    let r = re("a ");
    let found = t.search(&r, END, Direction::Backward).unwrap();
    assert_eq!(found, m(p(0, 1), p(0, 2)));
    assert!(t.is_match(&r, found));
    let r = re(" bc");
    let found = t.search(&r, END, Direction::Backward).unwrap();
    assert_eq!(found, m(p(0, 2), p(1, 1)));
    assert!(t.is_match(&r, found));
}

#[test]
fn a_match_is_gone_once_its_cells_change_or_leave() {
    let config = meltty_term::TermConfig {
        scrollback_lines: 2,
        ..meltty_term::TermConfig::default()
    };
    let mut t = new_term_with(20, 2, config);
    t.advance(b"error 1\r\nok");
    let r = re(r"error \d");
    let found = t.search(&r, END, Direction::Backward).unwrap();
    assert!(t.is_match(&r, found));
    // Overwritten in place.
    t.advance(b"\x1b[1;1Herror x");
    assert!(!t.is_match(&r, found));
    t.advance(b"\x1b[1;1Herror 2");
    assert!(t.is_match(&r, found), "the same cells match again");
    // Scrolled out of the history.
    t.advance(b"\x1b[2;1H\r\n1\r\n2\r\n3\r\n4");
    assert!(t.grid().first_line() > found.start.line);
    assert!(!t.is_match(&r, found));
    assert!(!t.is_match(&r, m(p(u64::MAX - 1, 0), p(u64::MAX, 0))));
}

#[test]
fn a_match_moved_by_a_reflow_is_not_where_it_was() {
    let lines: Vec<String> = (0..20)
        .map(|i| format!("{}error-{i:02}", "x".repeat(26)))
        .collect();
    let mut t = term(40, 5, lines.join("\r\n").as_bytes());
    let r = re(r"error-\d+");
    let found = t.search(&r, END, Direction::Backward).unwrap();
    assert_eq!(t.text_between(found.start, found.end), "error-19");
    t.resize(size(20, 5));
    let moved = t.search(&r, END, Direction::Backward).unwrap();
    assert_eq!(t.text_between(moved.start, moved.end), "error-19");
    assert_ne!(moved, found);
    assert!(t.is_match(&r, moved));
    assert!(!t.is_match(&r, found));
}

// ----- showing matches ---------------------------------------------------------------------

/// Lines "l0" to "l29" on a 5-row terminal.
fn thirty_lines() -> Terminal {
    let lines: Vec<String> = (0..30).map(|i| format!("l{i}")).collect();
    term(10, 5, lines.join("\r\n").as_bytes())
}

#[test]
fn reveal_line_centres_a_line_above_the_viewport() {
    let mut t = thirty_lines();
    let m = t.search(&re("l10$"), END, Direction::Backward).unwrap();
    assert!(t.reveal_line(m.start.line));
    assert_eq!(t.grid().viewport_top_line(), 8);
}

#[test]
fn reveal_line_leaves_a_visible_line_alone() {
    let mut t = thirty_lines();
    t.scroll_to_line(8);
    for line in 8..13 {
        assert!(!t.reveal_line(line));
    }
    assert_eq!(t.grid().viewport_top_line(), 8);
}

#[test]
fn reveal_line_below_the_viewport_scrolls_down() {
    let mut t = thirty_lines();
    t.scroll_to_line(0);
    assert!(t.reveal_line(20));
    assert_eq!(t.grid().viewport_top_line(), 18);
    assert!(t.reveal_line(29));
    assert_eq!(t.display_offset(), 0, "clamped at the live screen");
}

#[test]
fn reveal_line_near_the_top_is_clamped() {
    let mut t = thirty_lines();
    assert!(t.reveal_line(1));
    assert_eq!(t.grid().viewport_top_line(), 0);
}
