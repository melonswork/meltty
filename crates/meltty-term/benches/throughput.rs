//! Throughput of the VT parser and terminal core, in bytes per second.
//!
//! Each workload is a few MiB of generated PTY output fed through
//! `Terminal::advance` (parser + handlers + grid) on a 120×40 terminal
//! with the default 10 000 lines of scrollback, in steady state (the
//! scrollback is full, so rows are recycled). A parser-only group with a
//! no-op performer shows how much of the time is parsing.
//!
//! Run with `mise run bench` (or `cargo bench -p meltty-term`).

use std::fmt::Write;
use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use meltty_term::{TermConfig, TermSize, Terminal};
use meltty_vt::{Params, Parser, Perform};

const COLS: u16 = 120;
const ROWS: u16 = 40;
/// Approximate size of every workload.
const TARGET_LEN: usize = 4 << 20;

/// xorshift64: deterministic pseudo-random workloads.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Lines of printable ASCII of varying length, like `cat` of source code
/// or logs.
fn plain_ascii() -> Vec<u8> {
    let mut rng = Rng(1);
    let words = [
        "fn",
        "let",
        "mut",
        "self",
        "return",
        "match",
        "Some(x)",
        "None",
        "=>",
        "{",
        "}",
        "//",
        "the",
        "quick",
        "brown",
        "fox",
        "jumps",
        "over",
        "lazy",
        "dog",
        "0x1f2e",
        "12345",
        "error:",
        "warning:",
        "INFO",
        "[2026-12-14T10:00:00Z]",
        "path/to/file.rs:42:7",
    ];
    let mut out = String::with_capacity(TARGET_LEN + 256);
    while out.len() < TARGET_LEN {
        let indent = rng.below(4) * 4;
        out.extend(std::iter::repeat_n(' ', indent));
        let target = rng.below(100);
        let mut len = indent;
        while len < target {
            let w = words[rng.below(words.len())];
            out.push_str(w);
            out.push(' ');
            len += w.len() + 1;
        }
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// Colourful output: `ls --color` listings and compiler diagnostics with
/// bold, 16, 256 and 24-bit colours.
fn sgr_heavy() -> Vec<u8> {
    let mut rng = Rng(2);
    let names = [
        "Cargo.toml",
        "src",
        "target",
        "README.md",
        "build.rs",
        "main.rs",
        "lib.rs",
        "tests",
    ];
    let mut out = String::with_capacity(TARGET_LEN + 256);
    while out.len() < TARGET_LEN {
        match rng.below(3) {
            0 => {
                // ls --color
                for _ in 0..6 {
                    let name = names[rng.below(names.len())];
                    let style =
                        ["01;34", "01;32", "00", "01;36", "40;31;01", "38;5;208"][rng.below(6)];
                    let _ = write!(out, "\x1b[{style}m{name}\x1b[0m  ");
                }
                out.push_str("\r\n");
            }
            1 => {
                // rustc-style diagnostic
                let _ = write!(
                    out,
                    "\x1b[0m\x1b[1m\x1b[38;5;9merror[E0{}]\x1b[0m\x1b[0m\x1b[1m: mismatched types\x1b[0m\r\n\
                     \x1b[0m  \x1b[0m\x1b[0m\x1b[1m\x1b[38;5;12m--> \x1b[0m\x1b[0msrc/main.rs:{}:{}\x1b[0m\r\n\
                     \x1b[0m\x1b[1m\x1b[38;5;12m   |\x1b[0m\r\n",
                    rng.below(1000),
                    rng.below(500),
                    rng.below(80)
                );
            }
            _ => {
                // truecolour syntax highlighting (bat, delta)
                for _ in 0..8 {
                    let (r, g, b) = (rng.below(256), rng.below(256), rng.below(256));
                    let _ = write!(
                        out,
                        "\x1b[38;2;{r};{g};{b}mtoken{}\x1b[39m ",
                        rng.below(100)
                    );
                }
                out.push_str("\x1b[0m\r\n");
            }
        }
    }
    out.into_bytes()
}

/// Mixed scripts: accented Latin, Cyrillic, CJK, emoji (with ZWJ
/// sequences and VS16) interleaved with ASCII.
fn mixed_utf8() -> Vec<u8> {
    let mut rng = Rng(3);
    let words = [
        "zażółć",
        "gęślą",
        "jaźń",
        "привет",
        "мир",
        "日本語",
        "漢字",
        "テキスト",
        "한국어",
        "中文字符",
        "👍",
        "🎉",
        "👨\u{200D}👩\u{200D}👧",
        "❤\u{FE0F}",
        "🇵🇱",
        "e\u{301}",
        "naïve",
        "hello",
        "world",
        "ascii",
        "text",
    ];
    let mut out = String::with_capacity(TARGET_LEN + 256);
    while out.len() < TARGET_LEN {
        let n = 3 + rng.below(12);
        for _ in 0..n {
            out.push_str(words[rng.below(words.len())]);
            out.push(' ');
        }
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// Full-screen redraws of a cursor-addressed application (vim, htop):
/// every frame positions the cursor on each row, sets colours, writes the
/// row and erases the rest of the line.
fn cursor_redraw() -> Vec<u8> {
    let mut rng = Rng(4);
    let mut out = String::with_capacity(TARGET_LEN + 4096);
    while out.len() < TARGET_LEN {
        out.push_str("\x1b[?2026h\x1b[?25l\x1b[H");
        for row in 1..=ROWS {
            let _ = write!(out, "\x1b[{row};1H");
            if row == 1 {
                // A status bar.
                out.push_str(
                    "\x1b[30;46m CPU [||||||||||      42.0%]  Mem [|||||   1.2G/16G] \x1b[K\x1b[0m",
                );
                continue;
            }
            let _ = write!(
                out,
                "\x1b[38;5;{}m{:>5}\x1b[0m ",
                rng.below(256),
                rng.below(99_999)
            );
            let len = rng.below(usize::from(COLS) - 10);
            let mut written = 0;
            while written < len {
                let token =
                    ["let ", "x ", "= ", "foo", "(bar)", "; ", "    ", "// c"][rng.below(8)];
                if rng.below(4) == 0 {
                    let _ = write!(out, "\x1b[1;3{}m{token}\x1b[22;39m", rng.below(8));
                } else {
                    out.push_str(token);
                }
                written += token.len();
            }
            out.push_str("\x1b[K");
        }
        let _ = write!(
            out,
            "\x1b[{};{}H\x1b[?25h\x1b[?2026l",
            rng.below(40) + 1,
            rng.below(120) + 1
        );
    }
    out.into_bytes()
}

/// Lines scrolled inside a scroll region on the alternate screen, the
/// way a pager or editor with a status line scrolls (vtebench's
/// `scrolling_top_region`): the region leaves out the top row, and every
/// line feed at its bottom margin scrolls it.
fn scroll_region() -> Vec<u8> {
    let mut out = format!("\x1b[?1049h\x1b[2;{ROWS}r").into_bytes();
    while out.len() < TARGET_LEN {
        out.extend_from_slice(b"y\n");
    }
    out
}

/// Runs of consecutive code points from many scripts with no ASCII
/// between them (vtebench's `unicode`): Latin, Greek, Cyrillic with
/// combining marks, Devanagari, Ethiopic, symbols, box drawing, braille,
/// CJK, Hangul and emoji.
fn unicode_blocks() -> Vec<u8> {
    let blocks = [
        0xA1..=0x304,
        0x370..=0x487,
        0x910..=0x945,
        0x1200..=0x135A,
        0x1D00..=0x1DBF,
        0x1E00..=0x1FFF,
        0x2100..=0x28FF,
        0x2E80..=0x2FD5,
        0x3041..=0x30FF,
        0x4E00..=0x9FEF,
        0xAC00..=0xD7A3,
        0x1F600..=0x1F64F,
    ];
    let mut out = String::with_capacity(TARGET_LEN + 256);
    while out.len() < TARGET_LEN {
        for block in blocks.clone() {
            out.extend(block.filter_map(char::from_u32));
        }
        out.push('\n');
    }
    out.into_bytes()
}

fn workloads() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("plain_ascii", plain_ascii()),
        ("sgr_heavy", sgr_heavy()),
        ("mixed_utf8", mixed_utf8()),
        ("cursor_redraw", cursor_redraw()),
        ("scroll_region", scroll_region()),
        ("unicode_blocks", unicode_blocks()),
    ]
}

fn new_terminal() -> Terminal {
    let size = TermSize {
        cols: COLS,
        rows: ROWS,
        cell_width: 9,
        cell_height: 18,
    };
    Terminal::new(size, TermConfig::default())
}

fn terminal(c: &mut Criterion) {
    let mut group = c.benchmark_group("terminal");
    group
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(4));
    for (name, data) in workloads() {
        group.throughput(Throughput::Bytes(data.len() as u64));
        let mut term = new_terminal();
        // Reach steady state: full scrollback, recycled rows.
        for _ in 0..4 {
            term.advance(&data);
        }
        term.drain_events().for_each(drop);
        group.bench_function(name, |b| {
            b.iter(|| {
                term.advance(black_box(&data));
                term.drain_events().for_each(drop);
            })
        });
    }
    group.finish();
}

/// A performer that does nothing, to measure the parser alone.
struct Null(u64);

impl Perform for Null {
    fn print(&mut self, c: char) {
        self.0 = self.0.wrapping_add(c as u64);
    }

    fn print_str(&mut self, s: &str) {
        self.0 = self.0.wrapping_add(s.len() as u64);
    }

    fn execute(&mut self, byte: u8) {
        self.0 = self.0.wrapping_add(u64::from(byte));
    }

    fn csi_dispatch(&mut self, params: &Params, _intermediates: &[u8], action: u8) {
        self.0 = self.0.wrapping_add(params.len() as u64 + u64::from(action));
    }
}

fn parser(c: &mut Criterion) {
    let mut group = c.benchmark_group("parser");
    group
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    for (name, data) in workloads() {
        group.throughput(Throughput::Bytes(data.len() as u64));
        let mut parser = Parser::new();
        let mut null = Null(0);
        group.bench_function(name, |b| {
            b.iter(|| parser.advance(&mut null, black_box(&data)))
        });
        black_box(null.0);
    }
    group.finish();
}

criterion_group!(benches, terminal, parser);
criterion_main!(benches);
