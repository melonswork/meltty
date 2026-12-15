//! Row timestamps: when text was last written into each row
//! (`Row::time`), kept through scrolling, scrollback and reflow.

mod common;

use common::*;
use meltty_term::{RenderSnapshot, Scroll, Terminal};

/// A `cols`×`rows` terminal whose clock reads `time`.
fn at(cols: u16, rows: u16, time: u32) -> Terminal {
    let mut t = new_term(cols, rows);
    t.set_fixed_time(Some(time));
    t
}

/// The time of every screen row.
fn screen_times(t: &Terminal) -> Vec<u32> {
    t.grid().screen().map(|(_, row)| row.time()).collect()
}

/// The time of every stored line, history first.
fn all_times(t: &Terminal) -> Vec<u32> {
    t.grid().lines().map(|(_, row)| row.time()).collect()
}

#[test]
fn printing_stamps_the_row_written_to() {
    let mut t = at(10, 3, 100);
    t.advance(b"one\r\n");
    t.set_fixed_time(Some(200));
    t.advance(b"two");
    assert_eq!(screen_times(&t), [100, 200, 0], "untouched rows have none");
}

#[test]
fn rewriting_a_row_updates_its_time() {
    let mut t = at(10, 2, 100);
    t.advance(b"prompt$ ");
    t.set_fixed_time(Some(150));
    t.advance(b"l");
    t.set_fixed_time(Some(160));
    t.advance(b"\x08\x1b[K");
    assert_eq!(screen_times(&t)[0], 150, "erasing is not writing");
    t.advance(b"ls");
    assert_eq!(screen_times(&t)[0], 160);
}

#[test]
fn moving_the_cursor_and_line_feeds_stamp_nothing() {
    let mut t = at(10, 4, 100);
    t.advance(b"\r\n\r\n\x1b[2;5H\x1b[1A");
    assert_eq!(screen_times(&t), [0, 0, 0, 0]);
}

#[test]
fn every_way_of_printing_stamps() {
    // Wide characters, combining marks, REP, insert mode and text
    // sizing, each on its own row.
    let mut t = at(20, 6, 42);
    t.advance("日本\r\n".as_bytes());
    t.set_fixed_time(Some(43));
    t.advance(b"\x1b[3;1H");
    t.advance("e\u{301}".as_bytes());
    t.set_fixed_time(Some(44));
    t.advance(b"\x1b[4;1Hx\x1b[5b");
    t.set_fixed_time(Some(45));
    t.advance(b"\x1b[5;1H\x1b[4hab\x1b[4l");
    t.set_fixed_time(Some(46));
    t.advance(b"\x1b[6;1H\x1b]66;w=2;W\x07");
    assert_eq!(screen_times(&t), [42, 0, 43, 44, 45, 46]);
}

#[test]
fn clearing_a_row_forgets_its_time() {
    let mut t = at(10, 3, 100);
    t.advance(b"a\r\nb\r\nc");
    t.advance(b"\x1b[2;1H\x1b[2K");
    assert_eq!(screen_times(&t), [100, 100, 100], "EL keeps the row's time");
    t.advance(b"\x1b[2J");
    assert_eq!(screen_times(&t), [0, 0, 0]);
}

#[test]
fn times_move_into_the_scrollback() {
    let mut t = at(10, 2, 1);
    t.advance(b"a\r\n");
    t.set_fixed_time(Some(2));
    t.advance(b"b\r\n");
    t.set_fixed_time(Some(3));
    t.advance(b"c");
    assert_eq!(all_times(&t), [1, 2, 3]);
    assert!(t.scroll_display(Scroll::Top));
    let viewport: Vec<u32> = t.grid().viewport().map(|(_, r)| r.time()).collect();
    assert_eq!(viewport, [1, 2]);
}

#[test]
fn scrolled_in_rows_start_without_a_time() {
    let mut t = at(10, 3, 7);
    t.advance(b"a\r\nb\r\nc\x1b[1;3r\x1b[3;1H\n");
    let times = screen_times(&t);
    assert_eq!(times[2], 0, "the new bottom row of the region");
}

#[test]
fn reflow_keeps_the_newest_time_of_a_line() {
    let mut t = at(4, 4, 10);
    // "abcdef" wraps after "abcd"; its second row is written later.
    t.advance(b"abcd");
    t.set_fixed_time(Some(20));
    t.advance(b"ef\r\n");
    t.set_fixed_time(Some(30));
    t.advance(b"xy");
    assert_eq!(screen_times(&t), [10, 20, 30, 0]);
    t.resize(size(8, 4));
    check_invariants(&t);
    assert_eq!(screen(&t)[0], "abcdef");
    assert_eq!(screen_times(&t)[..2], [20, 30]);
    // Narrowing again: both rows of the line show the newest time.
    t.resize(size(3, 4));
    check_invariants(&t);
    let times = all_times(&t);
    assert_eq!(times[times.len() - 4..], [20, 20, 30, 0]);
}

#[test]
fn reflow_with_text_sizing_keeps_the_newest_time() {
    let mut t = at(6, 5, 10);
    t.advance(b"\x1b]66;s=2;A\x07bcd");
    t.set_fixed_time(Some(20));
    t.advance(b"efgh\r\n\r\n");
    t.set_fixed_time(Some(30));
    t.advance(b"z");
    t.resize(size(3, 6));
    check_invariants(&t);
    let times: Vec<u32> = all_times(&t).into_iter().filter(|&t| t != 0).collect();
    assert!(times.contains(&20) && times.contains(&30), "{times:?}");
    assert!(!times.contains(&10), "the line shows its newest time");
}

#[test]
fn alternate_screen_rows_have_their_own_times() {
    let mut t = at(10, 2, 5);
    t.advance(b"main");
    t.set_fixed_time(Some(6));
    t.advance(b"\x1b[?1049hfull");
    assert_eq!(screen_times(&t), [6, 0]);
    t.advance(b"\x1b[?1049l");
    assert_eq!(screen_times(&t), [5, 0]);
}

#[test]
fn a_full_reset_keeps_the_clock() {
    let mut t = at(10, 2, 9);
    t.advance(b"x\x1bcy");
    assert_eq!(screen_times(&t), [9, 0]);
}

#[test]
fn snapshots_carry_the_times() {
    let mut t = at(10, 2, 77);
    t.advance(b"hi");
    let mut snapshot = RenderSnapshot::new();
    snapshot.update(&t);
    let times: Vec<u32> = snapshot.rows().iter().map(|r| r.time()).collect();
    assert_eq!(times, [77, 0]);
}

#[test]
fn the_clock_is_used_without_a_fixed_time() {
    let mut t = new_term(10, 2);
    t.advance(b"now");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let time = u64::from(screen_times(&t)[0]);
    assert!(time.abs_diff(now) <= 5, "{time} vs {now}");
}
