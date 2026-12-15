//! Hostile input: random escape sequences, huge parameters and invalid
//! data must never panic, break the grid's invariants or grow without
//! bound.

mod common;

use common::*;
use meltty_term::{
    ColorScheme, Direction, Point, RegexSearch, RenderSnapshot, Scroll, SearchJob, SearchStep,
    SelectionType, Side, TermConfig, Terminal,
};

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

// ----- string sequences and user actions ------------------------------------------------------

/// OSC payload starts that reach the handlers.
const OSC_PREFIXES: &[&str] = &[
    "0;",
    "1;",
    "2;",
    "4;",
    "4;1;?",
    "4;300;rgb:1/2/3",
    "104;",
    "10;?",
    "11;#123",
    "12;",
    "110",
    "7;file://",
    "7;file://host/%",
    "8;",
    "8;id=",
    "8;;",
    "9;",
    "9;4;",
    "22;",
    "52;",
    "52;c;",
    "52;p;?",
    "99;",
    "99;i=",
    "99;d=0:",
    "99;p=",
    "99;e=1;",
    "133;A",
    "133;B",
    "133;C",
    "133;D;",
    "133;P;k=",
    "777;notify;",
    "1337;SetUserVar=",
    "1337;CurrentDir=",
    "1337;RemoteHost=",
    "1337;ClearScrollback",
    "1337;SetMark",
    "1337;Copy=:",
    "1337;File=",
    "1337;MultipartFile=",
    "1337;FilePart=",
    "1337;FileEnd",
    "1337;RequestAttention=",
    "1337;ReportCellSize",
];
/// DCS starts that reach the handlers.
const DCS_PREFIXES: &[&str] = &["$q", "+q", "q", "$qm", "$qr", "$q q", "+q544e", "+q436f;"];
/// Pieces of string payloads.
const STRING_FRAGMENTS: &[&str] = &[
    "",
    ";",
    ":",
    "=",
    "?",
    "a",
    "x=y",
    "%",
    "%4",
    "%41",
    "aGVsbG8=",
    "/",
    "https://example.com/",
    "file:///tmp",
    "-1",
    "0",
    "1",
    "4",
    "100",
    "65535",
    "99999999999",
    "rgb:",
    "#",
    "漢",
    "\u{1b}",
    "\u{7}",
    "\u{FFFD}",
    "d=1",
    "p=title",
    "p=body",
    "p=?",
    "p=close",
    "p=alive",
    "i=a",
    "e=1",
    "aid=x",
    "k=c",
    "cmdline_url=%20",
];

/// A string sequence (OSC or DCS) that a handler will parse.
fn string_piece(rng: &mut Rng, out: &mut Vec<u8>) {
    let pick = |rng: &mut Rng, list: &[&'static str]| list[rng.below(list.len() as u64) as usize];
    if rng.below(4) == 0 {
        out.extend_from_slice(b"\x1bP");
        out.extend_from_slice(pick(rng, DCS_PREFIXES).as_bytes());
    } else {
        out.extend_from_slice(b"\x1b]");
        out.extend_from_slice(pick(rng, OSC_PREFIXES).as_bytes());
    }
    for _ in 0..rng.below(6) {
        out.extend_from_slice(pick(rng, STRING_FRAGMENTS).as_bytes());
    }
    out.extend_from_slice([&b"\x07"[..], b"\x1b\\", b"", b"\x18"][rng.below(4) as usize]);
}

/// A point around the stored lines, sometimes just outside them.
fn random_point(rng: &mut Rng, t: &Terminal) -> Point {
    let g = t.grid();
    let span = g.end_line() - g.first_line() + 4;
    let line = (g.first_line() + rng.below(span)).saturating_sub(2);
    Point::new(line, rng.below(g.cols() as u64 + 3) as usize)
}

/// `true` if `p` is a cell of the active grid.
fn in_grid(t: &Terminal, p: Point) -> bool {
    let g = t.grid();
    p.line >= g.first_line() && p.line < g.end_line() && p.col < g.cols()
}

/// One random thing the application does to the terminal.
fn user_action(rng: &mut Rng, t: &mut Terminal, searches: &[RegexSearch]) {
    const TYPES: [SelectionType; 4] = [
        SelectionType::Simple,
        SelectionType::Block,
        SelectionType::Semantic,
        SelectionType::Lines,
    ];
    let side = |rng: &mut Rng| {
        if rng.below(2) == 0 {
            Side::Left
        } else {
            Side::Right
        }
    };
    let direction = |rng: &mut Rng| {
        if rng.below(2) == 0 {
            Direction::Forward
        } else {
            Direction::Backward
        }
    };
    let search = &searches[rng.below(searches.len() as u64) as usize];
    match rng.below(22) {
        0 => {
            let (ty, p, s) = (
                TYPES[rng.below(4) as usize],
                random_point(rng, t),
                side(rng),
            );
            t.start_selection(ty, p, s);
        }
        1 => {
            let (p, s) = (random_point(rng, t), side(rng));
            t.update_selection(p, s);
        }
        2 => {
            let _ = t.selection_text();
        }
        3 => {
            t.select_all();
        }
        4 => {
            let (p, d) = (random_point(rng, t), direction(rng));
            if let Some(m) = t.search(search, p, d) {
                assert!(in_grid(t, m.start) && in_grid(t, m.end) && m.start <= m.end);
            }
        }
        5 => {
            let mut job = SearchJob::new(random_point(rng, t), direction(rng));
            for _ in 0..1000 {
                if t.search_step(search, &mut job, 1 + rng.below(8) as usize) != SearchStep::Pending
                {
                    break;
                }
            }
        }
        6 => {
            for m in t.visible_matches(search) {
                assert!(in_grid(t, m.start) && in_grid(t, m.end) && m.start <= m.end);
            }
        }
        7 => {
            let p = random_point(rng, t);
            if let Some(url) = t.url_at(p) {
                assert!(in_grid(t, url.start) && in_grid(t, url.end));
                assert!(!url.url.is_empty());
            }
            let _ = t.link_at(p);
        }
        8 => {
            let line = random_point(rng, t).line;
            let _ = (t.prev_prompt(line), t.next_prompt(line));
        }
        9 => {
            t.scroll_to_prompt(direction(rng));
        }
        10 => {
            if let Some(range) = t.last_command_output() {
                assert!(in_grid(t, range.start) && in_grid(t, range.end));
            }
            t.select_last_command_output();
        }
        11 => t.clear_above_cursor(),
        12 => t.clear_scrollback(),
        13 => {
            if rng.below(10) == 0 {
                t.reset();
            }
        }
        14 => t.set_config(TermConfig {
            scrollback_lines: rng.below(50) as usize,
            word_separators: ["", "/", ",;: "][rng.below(3) as usize].to_owned(),
            max_osc_bytes: 256,
            max_apc_bytes: 64,
            ..TermConfig::default()
        }),
        15 => t.resize(size(rng.below(40) as u16, rng.below(15) as u16)),
        16 => {
            t.scroll_display(Scroll::Delta(rng.below(20) as isize - 10));
        }
        17 => {
            let (a, b) = (random_point(rng, t), random_point(rng, t));
            let _ = t.text_between(a, b);
        }
        18 => {
            let p = t.viewport_point(rng.below(50) as usize, rng.below(20) as usize);
            assert!(in_grid(t, p));
        }
        19 => t.set_color_scheme(if rng.below(2) == 0 {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        }),
        _ => t.clear_selection(),
    }
    if let Some(range) = t.selection_range() {
        assert!(in_grid(t, range.start), "selection start {range:?}");
        assert!(in_grid(t, range.end), "selection end {range:?}");
    }
}

#[test]
fn random_strings_and_user_actions_keep_invariants() {
    let mut rng = Rng(0x5DEE_CE66_D1CE_4E5B);
    let searches: Vec<RegexSearch> = ["a", r"\w+", "(?m)^", "$", "漢", ".", "x|https?://"]
        .iter()
        .map(|p| RegexSearch::new(p).expect("valid pattern"))
        .collect();
    let mut snapshot = RenderSnapshot::new();
    for round in 0..120 {
        let config = TermConfig {
            scrollback_lines: rng.below(50) as usize,
            max_osc_bytes: 256,
            max_apc_bytes: 64,
            ..TermConfig::default()
        };
        let mut t = new_term_with(1 + rng.below(30) as u16, 1 + rng.below(12) as u16, config);
        let mut input = Vec::new();
        for _ in 0..150 {
            input.clear();
            for _ in 0..1 + rng.below(6) {
                if rng.below(2) == 0 {
                    string_piece(&mut rng, &mut input);
                } else {
                    piece(&mut rng, &mut input);
                }
            }
            t.advance(&input);
            user_action(&mut rng, &mut t, &searches);
            if rng.below(8) == 0 {
                snapshot.update(&t);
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
fn random_strings_split_anywhere_give_the_same_state() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for _ in 0..40 {
        let mut input = Vec::new();
        for _ in 0..60 {
            if rng.below(2) == 0 {
                string_piece(&mut rng, &mut input);
            } else {
                piece(&mut rng, &mut input);
            }
        }
        let (t, _) = feed(12, 5, &input);
        check_invariants(&t);
    }
}
