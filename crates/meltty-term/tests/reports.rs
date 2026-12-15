//! Queries and replies (DA, DSR/CPR, XTVERSION, XTWINOPS), DECSCUSR and
//! DECSTR.

mod common;

use common::*;
use meltty_term::{CellFlags, Color, CursorShape, CursorStyle, TermConfig, TermEvent, TermModes};

fn reply_to(input: &[u8]) -> String {
    let (_, events) = feed(80, 24, input);
    replies(&events)
}

// ----- device attributes ----------------------------------------------------------------

#[test]
fn da1() {
    assert_eq!(reply_to(b"\x1b[c"), "\x1b[?62;4;22;52c");
    assert_eq!(reply_to(b"\x1b[0c"), "\x1b[?62;4;22;52c");
    assert_eq!(reply_to(b"\x1b[1c"), "", "non-zero parameter is not DA1");
}

#[test]
fn da1_advertises_osc52_only_while_programs_may_copy() {
    let config = TermConfig {
        osc52_copy: false,
        ..TermConfig::default()
    };
    let (_, events) = feed_into(|| new_term_with(80, 24, config.clone()), b"\x1b[c");
    assert_eq!(replies(&events), "\x1b[?62;4;22c");
    let mut t = new_term_with(80, 24, config);
    t.set_config(TermConfig::default());
    t.advance(b"\x1b[c");
    let events: Vec<TermEvent> = t.drain_events().collect();
    assert_eq!(replies(&events), "\x1b[?62;4;22;52c", "after a reload");
}

#[test]
fn da2() {
    let version = env!("CARGO_PKG_VERSION");
    let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap());
    let n = parts.next().unwrap() * 10_000 + parts.next().unwrap() * 100 + parts.next().unwrap();
    assert_eq!(reply_to(b"\x1b[>c"), format!("\x1b[>1;{n};0c"));
    assert_eq!(reply_to(b"\x1b[>0c"), format!("\x1b[>1;{n};0c"));
}

#[test]
fn da3() {
    assert_eq!(reply_to(b"\x1b[=c"), "\x1bP!|00000000\x1b\\");
}

#[test]
fn xtversion() {
    let expected = format!("\x1bP>|meltty {}\x1b\\", env!("CARGO_PKG_VERSION"));
    assert_eq!(reply_to(b"\x1b[>q"), expected);
    assert_eq!(reply_to(b"\x1b[>0q"), expected);
}

#[test]
fn replies_are_coalesced_in_order() {
    let (_, events) = feed(80, 24, b"\x1b[5n\x1b[c\x1b[6n");
    assert_eq!(events.len(), 1);
    assert_eq!(replies(&events), "\x1b[0n\x1b[?62;4;22;52c\x1b[1;1R");
}

// ----- DSR -----------------------------------------------------------------------------------

#[test]
fn dsr_status() {
    assert_eq!(reply_to(b"\x1b[5n"), "\x1b[0n");
}

#[test]
fn dsr_unknown_is_ignored() {
    assert_eq!(reply_to(b"\x1b[7n\x1b[n"), "");
}

#[test]
fn cpr() {
    assert_eq!(reply_to(b"\x1b[5;10H\x1b[6n"), "\x1b[5;10R");
    assert_eq!(reply_to(b"\x1b[6n"), "\x1b[1;1R");
}

#[test]
fn cpr_at_pending_wrap_reports_last_column() {
    let (_, events) = feed(5, 3, b"abcde\x1b[6n");
    assert_eq!(replies(&events), "\x1b[1;5R");
}

#[test]
fn cpr_honours_origin_mode() {
    let input = b"\x1b[5;10r\x1b[?6h\x1b[2;3H\x1b[6n";
    assert_eq!(reply_to(input), "\x1b[2;3R");
    let input = b"\x1b[?69h\x1b[5;20s\x1b[5;10r\x1b[?6h\x1b[2;3H\x1b[6n";
    assert_eq!(reply_to(input), "\x1b[2;3R");
    let input = b"\x1b[5;10r\x1b[2;3H\x1b[6n";
    assert_eq!(reply_to(input), "\x1b[2;3R", "without DECOM");
}

#[test]
fn decxcpr() {
    assert_eq!(reply_to(b"\x1b[3;4H\x1b[?6n"), "\x1b[?3;4;1R");
}

#[test]
fn color_scheme_query() {
    assert_eq!(reply_to(b"\x1b[?996n"), "\x1b[?997;1n");
}

// ----- XTWINOPS ------------------------------------------------------------------------------

#[test]
fn xtwinops_size_reports() {
    // 80×24 cells of 10×20 pixels.
    assert_eq!(reply_to(b"\x1b[14t"), "\x1b[4;480;800t");
    assert_eq!(reply_to(b"\x1b[14;2t"), "\x1b[4;480;800t");
    assert_eq!(reply_to(b"\x1b[16t"), "\x1b[6;20;10t");
    assert_eq!(reply_to(b"\x1b[18t"), "\x1b[8;24;80t");
    assert_eq!(reply_to(b"\x1b[19t"), "\x1b[9;24;80t");
}

#[test]
fn xtwinops_window_manipulation_is_ignored() {
    assert_eq!(reply_to(b"\x1b[8;10;10t\x1b[3;0;0t\x1b[2t\x1b[t"), "");
}

#[test]
fn title_stack_without_title_changes_nothing() {
    let (t, events) = feed(80, 24, b"\x1b[22;0t\x1b[23;0t\x1b[23;0t");
    assert_eq!(t.title(), None);
    assert!(events.is_empty());
}

// ----- DECSCUSR ------------------------------------------------------------------------------

fn style(input: &[u8]) -> CursorStyle {
    term(10, 3, input).cursor().style
}

#[test]
fn decscusr_shapes() {
    let cases: [(&[u8], CursorShape, bool); 6] = [
        (b"\x1b[1 q", CursorShape::Block, true),
        (b"\x1b[2 q", CursorShape::Block, false),
        (b"\x1b[3 q", CursorShape::Underline, true),
        (b"\x1b[4 q", CursorShape::Underline, false),
        (b"\x1b[5 q", CursorShape::Bar, true),
        (b"\x1b[6 q", CursorShape::Bar, false),
    ];
    for (input, shape, blinking) in cases {
        assert_eq!(style(input), CursorStyle { shape, blinking });
    }
}

#[test]
fn decscusr_zero_restores_configured_style() {
    let config = TermConfig {
        cursor_style: CursorStyle {
            shape: CursorShape::Bar,
            blinking: true,
        },
        ..TermConfig::default()
    };
    let t = feed_into(|| new_term_with(10, 3, config.clone()), b"\x1b[2 q\x1b[0 q").0;
    assert_eq!(t.cursor().style, config.cursor_style);
    let t = feed_into(|| new_term_with(10, 3, config.clone()), b"\x1b[2 q\x1b[ q").0;
    assert_eq!(t.cursor().style, config.cursor_style);
}

#[test]
fn decscusr_emits_event_on_change() {
    let (t, events) = feed(10, 3, b"\x1b[5 q");
    assert_eq!(events, [TermEvent::CursorStyleChanged(t.cursor().style)]);
    let (_, events) = feed(10, 3, b"\x1b[2 q");
    assert!(events.is_empty(), "the default style is a steady block");
}

#[test]
fn decscusr_invalid_is_ignored() {
    assert_eq!(style(b"\x1b[5 q\x1b[7 q").shape, CursorShape::Bar);
}

// ----- DECSTR --------------------------------------------------------------------------------

#[test]
fn decstr_resets_modes() {
    let t = term(
        10,
        5,
        b"\x1b[?25l\x1b[4h\x1b[?6h\x1b[?7l\x1b[?1h\x1b=\x1b[!p",
    );
    let m = t.modes();
    assert!(m.contains(TermModes::SHOW_CURSOR | TermModes::AUTOWRAP));
    assert!(!m.intersects(TermModes::INSERT | TermModes::ORIGIN));
    assert!(!t.keyboard_modes().app_cursor);
    assert!(!t.keyboard_modes().app_keypad);
}

#[test]
fn decstr_keeps_screen_and_cursor() {
    let t = term(10, 5, b"hello\x1b[3;4H\x1b[!p");
    assert_eq!(screen_str(&t), "hello");
    assert_eq!(cursor(&t), (3, 2));
}

#[test]
fn decstr_resets_pen_charsets_and_margins() {
    let t = term(10, 5, b"\x1b[1;31m\x1b(0\x1b[2;3r\x1b[!pq");
    let c = cell(&t, 0, 0);
    assert_eq!(c.c, 'q', "ASCII again");
    assert_eq!(c.fg, Color::Default);
    assert_eq!(c.flags, CellFlags::empty());
    // The full screen is the scroll region again.
    let t = term(10, 5, b"\x1b[2;3r\x1b[!pq\x1b[5;1H\n");
    assert_eq!(history(&t), ["q"]);
}

#[test]
fn decstr_resets_saved_cursor() {
    let t = term(10, 5, b"\x1b[3;3H\x1b7\x1b[!p\x1b[5;5H\x1b8");
    assert_eq!(cursor(&t), (0, 0));
}
