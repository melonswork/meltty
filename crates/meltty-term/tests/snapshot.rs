//! The render snapshot: visible rows, damage, cursor and colours.

mod common;

use common::*;
use meltty_term::{
    CursorShape, Palette, RenderSnapshot, Rgb, RowFlags, Scroll, TermConfig, Terminal,
};

fn snap(t: &Terminal) -> RenderSnapshot {
    let mut s = RenderSnapshot::new();
    s.update(t);
    s
}

fn texts(s: &RenderSnapshot) -> Vec<String> {
    s.rows()
        .iter()
        .map(|r| {
            let mut out = String::new();
            for c in r.cells() {
                c.push_text(&mut out);
            }
            out.trim_end().to_owned()
        })
        .collect()
}

fn damaged(s: &RenderSnapshot) -> Vec<usize> {
    s.damaged_rows().collect()
}

#[test]
fn rows_mirror_the_viewport() {
    let t = term(6, 3, b"a\r\nbcdefgh");
    let s = snap(&t);
    assert_eq!(s.cols(), 6);
    assert_eq!(texts(&s), ["a", "bcdefg", "h"]);
    assert_eq!(s.rows()[1].flags(), RowFlags::WRAPPED);
    assert!(s.rows()[1].is_wrapped());
    let lines: Vec<u64> = s.rows().iter().map(|r| r.line()).collect();
    let expected: Vec<u64> = t.grid().viewport().map(|(l, _)| l).collect();
    assert_eq!(lines, expected);
}

#[test]
fn first_update_is_full_damage() {
    let s = snap(&term(5, 3, b"x"));
    assert!(s.is_fully_damaged());
    assert!(s.is_damaged());
    assert_eq!(damaged(&s), [0, 1, 2]);
    assert!(s.is_cursor_damaged());
}

#[test]
fn unchanged_terminal_has_no_damage() {
    let mut t = term(5, 3, b"x");
    let mut s = snap(&t);
    t.advance(b"");
    s.update(&t);
    assert!(!s.is_fully_damaged());
    assert!(damaged(&s).is_empty());
    assert!(!s.is_cursor_damaged());
    assert!(!s.is_damaged());
    assert_eq!(texts(&s), ["x", "", ""], "undamaged rows keep their cells");
}

#[test]
fn only_changed_rows_are_damaged() {
    let mut t = term(5, 3, b"a\r\nb\r\nc");
    let mut s = snap(&t);
    t.advance(b"\x1b[2;1HB");
    s.update(&t);
    assert!(!s.is_fully_damaged());
    assert_eq!(damaged(&s), [1]);
    assert_eq!(texts(&s), ["a", "B", "c"]);
    assert!(s.is_cursor_damaged());
}

#[test]
fn cursor_movement_alone_damages_only_the_cursor() {
    let mut t = term(5, 3, b"abc");
    let mut s = snap(&t);
    t.advance(b"\x1b[1G");
    s.update(&t);
    assert!(damaged(&s).is_empty());
    assert!(s.is_cursor_damaged());
    assert!(s.is_damaged());
}

#[test]
fn scrolling_damages_moved_rows() {
    let mut t = term(5, 3, b"a\r\nb\r\nc");
    let mut s = snap(&t);
    t.advance(b"\r\nd");
    s.update(&t);
    assert_eq!(damaged(&s), [0, 1, 2]);
    assert_eq!(texts(&s), ["b", "c", "d"]);
}

#[test]
fn scroll_region_damages_the_region_only() {
    let mut t = term(5, 4, b"a\r\nb\r\nc\r\nd\x1b[2;3r");
    let mut s = snap(&t);
    t.advance(b"\x1b[3;1H\n");
    s.update(&t);
    assert_eq!(damaged(&s), [1, 2]);
    assert_eq!(texts(&s), ["a", "c", "", "d"]);
}

#[test]
fn viewport_scrolling() {
    let mut t = term(5, 2, b"1\r\n2\r\n3\r\n4");
    let mut s = snap(&t);
    t.scroll_display(Scroll::Delta(1));
    s.update(&t);
    assert_eq!(s.display_offset(), 1);
    assert_eq!(s.history_len(), 2);
    assert_eq!(texts(&s), ["2", "3"]);
    assert_eq!(damaged(&s), [0, 1]);
    assert_eq!(s.cursor().row, 2);
    assert!(!s.cursor().in_viewport);
    assert!(!s.cursor().visible);

    // Output while scrolled up keeps the viewport on the same lines.
    t.advance(b"\r\n5");
    s.update(&t);
    assert_eq!(texts(&s), ["2", "3"]);
    assert!(damaged(&s).is_empty());
}

#[test]
fn cursor_visible_in_viewport_when_partly_scrolled() {
    let mut t = term(5, 3, b"1\r\n2\r\n3\r\n4\x1b[2;1H");
    t.scroll_display(Scroll::Delta(1));
    let s = snap(&t);
    assert!(s.cursor().in_viewport);
    assert_eq!((s.cursor().col, s.cursor().row), (0, 2));
}

#[test]
fn resize_is_full_damage() {
    let mut t = term(5, 3, b"x");
    let mut s = snap(&t);
    t.resize(size(7, 4));
    s.update(&t);
    assert!(s.is_fully_damaged());
    assert_eq!(s.rows().len(), 4);
    assert_eq!(s.rows()[0].cells().len(), 7);
    assert_eq!(damaged(&s), [0, 1, 2, 3]);
}

#[test]
fn screen_switch_is_full_damage() {
    let mut t = term(5, 3, b"x");
    let mut s = snap(&t);
    t.advance(b"\x1b[?1049h");
    s.update(&t);
    assert!(s.is_fully_damaged());
    assert_eq!(texts(&s), ["", "", ""]);
    t.advance(b"\x1b[?1049l");
    s.update(&t);
    assert!(s.is_fully_damaged());
    assert_eq!(texts(&s), ["x", "", ""]);
}

#[test]
fn reverse_video_is_full_damage_and_swaps_background() {
    let mut t = term(5, 3, b"x");
    let mut s = snap(&t);
    let p = Palette::default();
    assert_eq!(s.background(), p.background);
    t.advance(b"\x1b[?5h");
    s.update(&t);
    assert!(s.is_fully_damaged());
    assert_eq!(s.background(), p.foreground);
    let c = s.cell_colors(&s.rows()[0].cells()[0]);
    assert_eq!((c.fg, c.bg), (p.background, p.foreground));
}

#[test]
fn reset_is_full_damage() {
    let mut t = term(5, 3, b"x");
    let mut s = snap(&t);
    t.advance(b"\x1bc");
    s.update(&t);
    assert!(s.is_fully_damaged());
    assert_eq!(texts(&s), ["", "", ""]);
}

#[test]
fn config_reload_updates_palette() {
    let mut t = term(5, 3, b"\x1b[31mx");
    let mut s = snap(&t);
    let mut palette = Palette::default();
    palette.colors[1] = Rgb::new(1, 2, 3);
    t.set_config(TermConfig {
        palette,
        ..TermConfig::default()
    });
    s.update(&t);
    assert!(s.is_fully_damaged());
    assert_eq!(s.cell_colors(&s.rows()[0].cells()[0]).fg, Rgb::new(1, 2, 3));
}

#[test]
fn snapshot_is_independent_of_the_terminal() {
    let mut t = term(5, 3, b"abc");
    let s = snap(&t);
    t.advance(b"\x1b[2J");
    assert_eq!(texts(&s), ["abc", "", ""]);
}

#[test]
fn cursor_state() {
    let s = snap(&term(5, 3, b"ab"));
    let c = s.cursor();
    assert_eq!((c.col, c.row), (2, 0));
    assert!(c.in_viewport && c.visible);
    assert!(!c.wide);
    assert_eq!(c.style.shape, CursorShape::Block);

    let s = snap(&term(5, 3, b"\x1b[?25l\x1b[6 q"));
    assert!(s.cursor().in_viewport);
    assert!(!s.cursor().visible);
    assert_eq!(s.cursor().style.shape, CursorShape::Bar);
    assert!(!s.cursor().style.blinking);
}

#[test]
fn cursor_on_wide_char() {
    let s = snap(&term(6, 2, "a漢\x1b[2G".as_bytes()));
    assert!(s.cursor().wide);
}

#[test]
fn cursor_colors_follow_the_cell() {
    let s = snap(&term(5, 2, b"\x1b[31;42mx\x1b[0m\x1b[1G"));
    let p = Palette::default();
    let cc = s.cursor_colors();
    assert_eq!(cc.cursor, p.color(1));
    assert_eq!(cc.text, p.color(2));

    let palette = Palette {
        cursor: Some(Rgb::new(9, 9, 9)),
        ..Palette::default()
    };
    let config = TermConfig {
        palette,
        ..TermConfig::default()
    };
    let mut t = new_term_with(5, 2, config);
    t.advance(b"\x1b[42mx\x1b[1G");
    let cc = snap(&t).cursor_colors();
    assert_eq!(cc.cursor, Rgb::new(9, 9, 9));
    assert_eq!(cc.text, p.color(2));
}

#[test]
fn modes_and_generation_are_copied() {
    let t = term(5, 2, b"\x1b[?2004h");
    let s = snap(&t);
    assert!(s.modes().contains(meltty_term::TermModes::BRACKETED_PASTE));
    assert_eq!(s.generation(), t.generation());
}
