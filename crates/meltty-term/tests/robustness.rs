//! Hostile input: random escape sequences, huge parameters and invalid
//! data must never panic, break the grid's invariants or grow without
//! bound.

mod common;

use common::*;
use meltty_term::{RenderSnapshot, Scroll, TermConfig, Terminal};

const PRIVATE: &[&str] = &["", "?", ">", "<", "="];
const INTERMEDIATE: &[&str] = &["", " ", "$", "!", "\"", "'", "*", "#"];
const PARAM_VALUES: &[&str] = &[
    "",
    "0",
    "1",
    "2",
    "3",
    "5",
    "6",
    "7",
    "9",
    "25",
    "47",
    "69",
    "1000",
    "1049",
    "2026",
    "65535",
    "99999999999",
];
const TEXT: &[&str] = &[
    "a",
    "hello ",
    "漢字",
    "👍",
    "e\u{301}",
    "\u{301}",
    "\u{200D}",
    "👨\u{200D}👩\u{200D}👧",
    "❤\u{FE0F}",
    "⌚\u{FE0E}",
    "\u{1F1F5}\u{1F1F1}\u{1F1F5}",
    "\u{10EEEE}\u{305}\u{30D}",
    "\u{9B}",
    "\u{FFFD}",
];

/// One random piece of terminal output.
fn piece(rng: &mut Rng, out: &mut Vec<u8>) {
    match rng.below(10) {
        // A control sequence with random parameters.
        0..=3 => {
            out.extend_from_slice(b"\x1b[");
            out.extend_from_slice(PRIVATE[rng.below(PRIVATE.len() as u64) as usize].as_bytes());
            for i in 0..rng.below(8) {
                if i > 0 {
                    out.push(if rng.below(4) == 0 { b':' } else { b';' });
                }
                let v = PARAM_VALUES[rng.below(PARAM_VALUES.len() as u64) as usize];
                out.extend_from_slice(v.as_bytes());
            }
            let inter = INTERMEDIATE[rng.below(INTERMEDIATE.len() as u64) as usize];
            out.extend_from_slice(inter.as_bytes());
            out.push(0x40 + rng.below(0x3F) as u8);
        }
        // An escape sequence.
        4 => {
            out.push(0x1b);
            if rng.below(3) == 0 {
                let inter = b"()*+-./# ";
                out.push(inter[rng.below(inter.len() as u64) as usize]);
            }
            out.push(0x30 + rng.below(0x4F) as u8);
        }
        // A string sequence, terminated or not.
        5 => {
            out.extend_from_slice(
                [&b"\x1b]"[..], b"\x1bP", b"\x1b_", b"\x1b^", b"\x1bX"][rng.below(5) as usize],
            );
            for _ in 0..rng.below(20) {
                out.push(rng.below(256) as u8);
            }
            out.extend_from_slice([&b"\x07"[..], b"\x1b\\", b"", b"\x18"][rng.below(4) as usize]);
        }
        // C0 controls.
        6 => out.push(rng.below(32) as u8),
        // Raw random bytes (invalid UTF-8, C1 bytes, DEL).
        7 => {
            for _ in 0..1 + rng.below(6) {
                out.push(rng.below(256) as u8);
            }
        }
        // Text.
        _ => {
            for _ in 0..1 + rng.below(4) {
                out.extend_from_slice(TEXT[rng.below(TEXT.len() as u64) as usize].as_bytes());
            }
        }
    }
}

#[test]
fn random_sequences_keep_invariants() {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let mut snapshot = RenderSnapshot::new();
    for round in 0..150 {
        let config = TermConfig {
            scrollback_lines: rng.below(50) as usize,
            max_osc_bytes: 64,
            max_apc_bytes: 64,
            ..TermConfig::default()
        };
        let mut t = new_term_with(1 + rng.below(30) as u16, 1 + rng.below(12) as u16, config);
        let mut input = Vec::new();
        for _ in 0..200 {
            input.clear();
            for _ in 0..1 + rng.below(6) {
                piece(&mut rng, &mut input);
            }
            t.advance(&input);
            match rng.below(20) {
                0 => t.resize(size(rng.below(40) as u16, rng.below(15) as u16)),
                1 => {
                    t.scroll_display(Scroll::Delta(rng.below(20) as isize - 10));
                }
                2 => snapshot.update(&t),
                _ => {}
            }
            check_invariants(&t);
            assert!(
                t.drain_events().count() <= 4096,
                "round {round}: event queue bound"
            );
        }
    }
}

#[test]
fn random_sequences_split_anywhere_give_the_same_state() {
    let mut rng = Rng(0x0123_4567_89AB_CDEF);
    for _ in 0..40 {
        let mut input = Vec::new();
        for _ in 0..80 {
            piece(&mut rng, &mut input);
        }
        // `feed` compares whole, byte-by-byte and chunked processing.
        let (t, _) = feed(12, 5, &input);
        check_invariants(&t);
    }
}

#[test]
fn every_csi_final_with_every_marker() {
    let params: &[&str] = &[
        "",
        "0",
        "1",
        "2;3",
        "65535",
        "65535;65535",
        "1:2:3",
        "4;65535",
        ";;;",
    ];
    for marker in PRIVATE {
        for inter in INTERMEDIATE {
            for p in params {
                let mut t = Terminal::new(size(10, 4), TermConfig::default());
                t.advance(b"ab\x1b[2;3Hcd\x1b[?1049h");
                for fin in 0x40u8..=0x7E {
                    let seq = format!("\x1b[{marker}{p}{inter}{}", char::from(fin));
                    t.advance(seq.as_bytes());
                    t.advance("x漢".as_bytes());
                    check_invariants(&t);
                }
                t.drain_events().for_each(drop);
            }
        }
    }
}

#[test]
fn huge_counts_are_bounded() {
    let mut t = Terminal::new(size(80, 24), TermConfig::default());
    let seqs: &[&[u8]] = &[
        b"\x1b[65535@",
        b"\x1b[65535P",
        b"\x1b[65535X",
        b"\x1b[65535L",
        b"\x1b[65535M",
        b"\x1b[65535S",
        b"\x1b[65535T",
        b"\x1b[65535I",
        b"\x1b[65535Z",
        b"\x1b[65535;65535H",
        b"\x1b[65535;65535r",
        b"\x1b[?69h\x1b[65535;65535s",
        b"\x1b[65535E",
        b"\x1b[65535F",
        b"\x1b[65535a",
        b"\x1b[65535e",
        b"\x1b[>65535u\x1b[<65535u\x1b[=65535;65535u",
        b"\x1b[22;0t",
    ];
    for _ in 0..1000 {
        for s in seqs {
            t.advance(s);
        }
    }
    check_invariants(&t);
    // Replies and events stay bounded even if nobody drains them.
    for _ in 0..10_000 {
        t.advance(b"\x1b[6n\x07\x1b[?1000h\x1b[?1000l");
    }
    assert!(t.drain_events().count() <= 4096);
}

#[test]
fn oversized_strings_are_dropped() {
    let config = TermConfig {
        max_osc_bytes: 1024,
        max_apc_bytes: 1024,
        ..TermConfig::default()
    };
    let mut t = new_term_with(10, 3, config);
    let mut big = b"\x1b]0;".to_vec();
    big.extend(std::iter::repeat_n(b'x', 1 << 20));
    big.extend_from_slice(b"\x07ok");
    t.advance(&big);
    assert_eq!(screen_str(&t), "ok");
    assert!(t.title().is_none());
}
