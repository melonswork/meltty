//! Queries and replies (DA, DSR/CPR, XTVERSION, XTWINOPS).

mod common;

use common::*;

fn reply_to(input: &[u8]) -> String {
    let (_, events) = feed(80, 24, input);
    replies(&events)
}

// ----- device attributes ----------------------------------------------------------------

#[test]
fn da1() {
    assert_eq!(reply_to(b"\x1b[c"), "\x1b[?62;22c");
    assert_eq!(reply_to(b"\x1b[0c"), "\x1b[?62;22c");
    assert_eq!(reply_to(b"\x1b[1c"), "", "non-zero parameter is not DA1");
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
    assert_eq!(replies(&events), "\x1b[0n\x1b[?62;22c\x1b[1;1R");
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
