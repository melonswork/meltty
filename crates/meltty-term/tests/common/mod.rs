//! Shared helpers for terminal tests.
//!
//! [`feed`] runs an input whole, byte by byte and in pseudo-random chunks
//! and asserts that the resulting terminal states are identical, so every
//! test also checks that sequences split across `advance` calls work.

// Each test binary uses a different subset of the helpers.
#![allow(dead_code)]

use std::fmt::Write;

use meltty_term::{Cell, CellFlags, Grid, OwnedCell, TermConfig, TermEvent, TermSize, Terminal};

/// Cell pixel size used by test terminals.
pub const CELL_W: u16 = 10;
pub const CELL_H: u16 = 20;

pub fn size(cols: u16, rows: u16) -> TermSize {
    TermSize {
        cols,
        rows,
        cell_width: CELL_W,
        cell_height: CELL_H,
    }
}

pub fn new_term(cols: u16, rows: u16) -> Terminal {
    Terminal::new(size(cols, rows), TermConfig::default())
}

pub fn new_term_with(cols: u16, rows: u16, config: TermConfig) -> Terminal {
    Terminal::new(size(cols, rows), config)
}

/// Feed `input` into fresh `cols`×`rows` terminals in several chunkings,
/// check they agree, and return one terminal plus the events it emitted.
pub fn feed(cols: u16, rows: u16, input: &[u8]) -> (Terminal, Vec<TermEvent>) {
    feed_into(|| new_term(cols, rows), input)
}

/// Like [`feed`] with a custom constructor.
pub fn feed_into(make: impl Fn() -> Terminal, input: &[u8]) -> (Terminal, Vec<TermEvent>) {
    let mut whole = make();
    whole.advance(input);
    let events: Vec<TermEvent> = whole.drain_events().collect();
    let expected = dump(&whole);

    let mut bytewise = make();
    for &b in input {
        bytewise.advance(&[b]);
    }
    let bytewise_events: Vec<TermEvent> = bytewise.drain_events().collect();
    assert_eq!(expected, dump(&bytewise), "byte-by-byte state differs");
    assert_eq!(events, bytewise_events, "byte-by-byte events differ");

    let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ input.len() as u64;
    let mut chunked = make();
    let mut rest = input;
    while !rest.is_empty() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let n = 1 + (seed % 9) as usize;
        let (a, b) = rest.split_at(n.min(rest.len()));
        chunked.advance(a);
        rest = b;
    }
    let chunked_events: Vec<TermEvent> = chunked.drain_events().collect();
    assert_eq!(expected, dump(&chunked), "chunked state differs");
    assert_eq!(events, chunked_events, "chunked events differ");

    (whole, events)
}

/// Feed and return just the terminal.
pub fn term(cols: u16, rows: u16, input: &[u8]) -> Terminal {
    feed(cols, rows, input).0
}

/// The visible screen rows as trimmed text.
pub fn screen(t: &Terminal) -> Vec<String> {
    t.grid().screen().map(|(_, row)| row.text()).collect()
}

/// The screen as one string, rows joined with `|`, trailing empty rows
/// dropped. Handy for compact assertions.
pub fn screen_str(t: &Terminal) -> String {
    let mut rows = screen(t);
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    rows.join("|")
}

/// History lines of the primary screen as text.
pub fn history(t: &Terminal) -> Vec<String> {
    let g = t.primary_grid();
    g.lines()
        .take(g.history_len())
        .map(|(_, row)| row.text())
        .collect()
}

/// `(col, row)` of the cursor.
pub fn cursor(t: &Terminal) -> (usize, usize) {
    let c = t.cursor();
    (c.col, c.row)
}

/// The cell at `(col, row)` of the screen.
pub fn cell(t: &Terminal, col: usize, row: usize) -> OwnedCell {
    t.grid()
        .screen_row(row)
        .expect("row in range")
        .cell(col)
        .detach()
}

/// Concatenated `PtyWrite` bytes from `events`.
pub fn replies(events: &[TermEvent]) -> String {
    let mut out = Vec::new();
    for e in events {
        if let TermEvent::PtyWrite(bytes) = e {
            out.extend_from_slice(bytes);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn dump_grid(out: &mut String, name: &str, g: &Grid) {
    let _ = writeln!(
        out,
        "{name}: {}x{} history={} dropped={} offset={}",
        g.cols(),
        g.rows(),
        g.history_len(),
        g.dropped_lines(),
        g.display_offset()
    );
    for (line, row) in g.lines() {
        let _ = write!(out, "{line} {:?} ", row.flags());
        for cell in row.cells() {
            if *cell == Cell::default() {
                out.push('.');
            } else {
                let _ = write!(out, "{cell:?}");
            }
        }
        out.push('\n');
    }
}

/// Everything observable about a terminal, as text.
pub fn dump(t: &Terminal) -> String {
    let mut out = String::new();
    dump_grid(&mut out, "primary", t.primary_grid());
    if t.is_alt_screen() {
        dump_grid(&mut out, "alternate", t.grid());
    }
    let _ = writeln!(out, "cursor {:?}", t.cursor());
    let _ = writeln!(out, "modes {:?}", t.modes());
    let _ = writeln!(out, "keyboard {:?}", t.keyboard_modes());
    let _ = writeln!(out, "mouse {:?}", t.mouse_modes());
    let _ = writeln!(out, "palette {:?}", t.palette());
    out
}

/// Structural invariants every grid must keep, whatever happened to it.
pub fn check_grid(g: &Grid) {
    assert!(
        g.history_len() <= g.history_limit(),
        "history over its limit"
    );
    assert!(
        g.history_limit() >= g.max_history(),
        "limit below the configured one"
    );
    assert!(
        g.display_offset() <= g.history_len(),
        "viewport past history"
    );
    assert_eq!(g.viewport().len(), g.rows());
    assert_eq!(g.screen().len(), g.rows());
    for (line, row) in g.lines() {
        assert_eq!(row.len(), g.cols(), "line {line} has the wrong width");
        let cells = row.cells();
        for (x, cell) in cells.iter().enumerate() {
            if cell.flags.contains(CellFlags::WIDE) {
                assert!(
                    cells
                        .get(x + 1)
                        .is_some_and(|c| c.flags.contains(CellFlags::WIDE_SPACER)),
                    "line {line}: wide cell {x} without spacer"
                );
            }
            if cell.flags.contains(CellFlags::WIDE_SPACER) {
                assert!(
                    x > 0 && cells[x - 1].flags.contains(CellFlags::WIDE),
                    "line {line}: spacer {x} without wide cell"
                );
            }
        }
    }
}

pub fn check_invariants(t: &Terminal) {
    check_grid(t.primary_grid());
    check_grid(t.grid());
    let c = t.cursor();
    assert!(c.col < t.cols(), "cursor column out of range");
    assert!(c.row < t.rows(), "cursor row out of range");
}

/// xorshift64
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}
