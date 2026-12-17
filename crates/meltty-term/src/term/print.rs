//! Printing text: autowrap, wide characters and grapheme clusters.
//!
//! Wrapping follows xterm: printing in the last column leaves the cursor
//! there with a pending wrap; the next printable character first moves to
//! the start of the next line (marking the row as soft-wrapped). A wide
//! character that does not fit in the last column wraps first, leaving a
//! [`LEADING_WIDE_SPACER`](CellFlags::LEADING_WIDE_SPACER) behind.

use super::{Pen, Terminal, grid_mut, wide_spacer};
use crate::cell::{Cell, CellFlags, MAX_GRAPHEME_TAIL};
use crate::modes::TermModes;
use crate::row::RowFlags;
use crate::unicode::{self, VS15, VS16};

/// Most characters [`Terminal::print_cells`] writes at once.
const STRETCH: usize = 64;

impl Terminal {
    /// Print a run of text (no C0 controls).
    pub(crate) fn print_text(&mut self, s: &str) {
        let bytes = s.as_bytes();
        if bytes.is_ascii() {
            self.print_ascii(bytes);
            return;
        }
        let mut rest = s;
        while let Some(&b) = rest.as_bytes().first() {
            if b.is_ascii() {
                let n = ascii_prefix_len(rest.as_bytes());
                let (ascii, tail) = rest.split_at(n);
                self.print_ascii(ascii.as_bytes());
                rest = tail;
            } else {
                let mut chars = rest.chars();
                if let Some(c) = chars.next() {
                    self.print_char(c);
                    rest = chars.as_str();
                    if unicode::own_cell_width(c, self.clustering()).is_some() {
                        let n = self.print_cells(rest);
                        rest = &rest[n..];
                    }
                }
            }
        }
    }

    /// Whether grapheme clustering (mode 2027) is on.
    fn clustering(&self) -> bool {
        self.modes.contains(TermModes::GRAPHEME_CLUSTERING)
    }

    /// Print the characters at the start of `s` that take cells of their
    /// own ([`unicode::own_cell_width`]), a stretch of a row at a time like
    /// ASCII. The character printed just before must be one of them too,
    /// so that the first does not join it.
    ///
    /// Returns how many bytes it printed. It stops at any other character,
    /// at a wide character that has to wrap, over a multicell character,
    /// and right away without autowrap or in insert mode: what is left is
    /// for [`print_char`](Terminal::print_char).
    fn print_cells(&mut self, s: &str) -> usize {
        if !self.modes.contains(TermModes::AUTOWRAP) || self.modes.contains(TermModes::INSERT) {
            return 0;
        }
        let clustering = self.clustering();
        let mut chars = ['\0'; STRETCH];
        let mut wide = [false; STRETCH];
        let mut printed = 0;
        loop {
            let rest = &s[printed..];
            match rest.chars().next() {
                Some(c) if unicode::own_cell_width(c, clustering).is_some() => {}
                _ => break,
            }
            if self.cursor.pending_wrap {
                self.wrap_line();
            }
            let (x, y) = (self.cursor.x, self.cursor.y);
            let limit = self.right_limit();
            // The characters that fit in the row, up to a stretch.
            let (mut n, mut end, mut len) = (0, x, 0);
            for c in rest.chars().take(STRETCH) {
                let Some(width) = unicode::own_cell_width(c, clustering) else {
                    break;
                };
                if end + width > limit {
                    break;
                }
                chars[n] = c;
                wide[n] = width == 2;
                n += 1;
                end += width;
                len += c.len_utf8();
            }
            if n == 0 || (self.multicell_active() && self.span_has_multicell(y, x..end)) {
                break;
            }
            self.cut_images(y, x..end);
            let pen = &self.cursor.pen;
            let row = grid_mut!(self).row_written(y);
            row.split_wide_at(x);
            row.split_wide_at(end);
            let mut cells = row.cells_mut_range(x..end);
            for (&c, &wide) in chars[..n].iter().zip(&wide[..n]) {
                let mut cell = pen.cell(c);
                if wide {
                    cell.flags.insert(CellFlags::WIDE);
                    cells[1] = wide_spacer(&cell);
                    cells[0] = cell;
                    cells = &mut cells[2..];
                } else {
                    cells[0] = cell;
                    cells = &mut cells[1..];
                }
            }
            if end == limit {
                self.cursor.x = limit - 1;
                self.cursor.pending_wrap = true;
            } else {
                self.cursor.x = end;
            }
            self.last_char = Some(chars[n - 1]);
            printed += len;
        }
        printed
    }

    /// Print printable ASCII: whole runs are written into the row at once.
    fn print_ascii(&mut self, mut run: &[u8]) {
        let Some(&last) = run.last() else {
            return;
        };
        if self.modes.contains(TermModes::INSERT) || !self.cursor.charsets.is_identity() {
            for &b in run {
                self.print_char(char::from(b));
            }
            return;
        }
        let autowrap = self.modes.contains(TermModes::AUTOWRAP);
        while !run.is_empty() {
            if self.cursor.pending_wrap {
                if autowrap {
                    self.wrap_line();
                } else {
                    // Without autowrap, characters past the margin overwrite
                    // the last column: only the final one survives there.
                    let x = self.cursor.x;
                    if self.multicell_active() && self.span_has_multicell(self.cursor.y, x..x + 1) {
                        // Over a multicell character text may move on.
                        for &b in run {
                            self.print_char(char::from(b));
                        }
                        return;
                    }
                    self.write_ascii(x, &[last]);
                    break;
                }
            }
            let x = self.cursor.x;
            let limit = self.right_limit();
            let n = run.len().min(limit - x);
            if self.multicell_active() && self.span_has_multicell(self.cursor.y, x..x + n) {
                // Text over multicell characters: one character at a time.
                for &b in run {
                    self.print_char(char::from(b));
                }
                return;
            }
            self.write_ascii(x, &run[..n]);
            run = &run[n..];
            if x + n == limit {
                self.cursor.x = limit - 1;
                self.cursor.pending_wrap = true;
            } else {
                self.cursor.x = x + n;
            }
        }
        self.last_char = Some(char::from(last));
    }

    /// Write ASCII `chunk` at column `x` of the cursor row with the pen.
    #[inline]
    fn write_ascii(&mut self, x: usize, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        let y = self.cursor.y;
        let end = x + chunk.len();
        self.cut_images(y, x..end);
        let pen = &self.cursor.pen;
        let row = grid_mut!(self).row_written(y);
        row.split_wide_at(x);
        row.split_wide_at(end);
        let cells = row.cells_mut_range(x..end);
        if pen.extra.is_none() {
            // The common case, without reference counting per cell.
            let (fg, bg, flags, underline) = (pen.fg, pen.bg, pen.flags, pen.underline);
            for (cell, &b) in cells.iter_mut().zip(chunk) {
                *cell = Cell {
                    c: char::from(b),
                    fg,
                    bg,
                    flags,
                    underline,
                    extra: None,
                };
            }
        } else {
            for (cell, &b) in cells.iter_mut().zip(chunk) {
                *cell = pen.cell(char::from(b));
            }
        }
    }

    /// Print one character.
    pub(crate) fn print_char(&mut self, c: char) {
        let c = if c.is_ascii() {
            self.cursor.charsets.map(c)
        } else {
            c
        };
        let clustering = self.modes.contains(TermModes::GRAPHEME_CLUSTERING);
        let Some(width) = unicode::char_width(c, clustering) else {
            return;
        };
        if !c.is_ascii() {
            match self.prev_cell() {
                Some(x) => {
                    let cell = &self.grid().row(self.cursor.y).cells()[x];
                    let joins = width == 0
                        || (clustering
                            && unicode::extends_cluster(cell.c, cell.grapheme_tail(), c));
                    if joins {
                        if !self.append_to_multicell(x, c) {
                            self.append_to_cell(x, c, clustering);
                        }
                        return;
                    }
                }
                // A zero-width character with nothing to attach to.
                None if width == 0 => return,
                None => {}
            }
        }
        self.write_char(c, width);
    }

    /// Column of the cell the previous character went into: the cell left
    /// of the cursor, or the cursor cell itself with a pending wrap.
    fn prev_cell(&self) -> Option<usize> {
        let x = if self.cursor.pending_wrap {
            self.cursor.x
        } else {
            self.cursor.x.checked_sub(1)?
        };
        let row = self.grid().row(self.cursor.y);
        if row.cells()[x].flags.contains(CellFlags::WIDE_SPACER) {
            x.checked_sub(1)
        } else {
            Some(x)
        }
    }

    /// Write `c` of `width` 1 or 2 at the cursor and advance.
    fn write_char(&mut self, c: char, width: usize) {
        self.write_with(width, |pen| pen.cell(c));
    }

    /// Write `cell`, whose text is `width` 1 or 2 cells wide, at the
    /// cursor and advance.
    fn write_cell(&mut self, cell: Cell, width: usize) {
        self.write_with(width, |_| cell);
    }

    /// Write the cell `make` makes with the pen, whose text is `width` 1
    /// or 2 cells wide, at the cursor and advance. (Made where it is
    /// stored: printing is a hot path.)
    #[inline(always)]
    fn write_with(&mut self, width: usize, make: impl FnOnce(&Pen) -> Cell) {
        let autowrap = self.modes.contains(TermModes::AUTOWRAP);
        if self.cursor.pending_wrap && autowrap {
            self.wrap_line();
        }
        let multicell = self.multicell_active();
        if multicell {
            self.clear_multicell_for_text(width);
        }
        let mut limit = self.right_limit();
        if width == 2 && self.cursor.x + 1 >= limit {
            if !autowrap {
                // It cannot fit and must not wrap: drop it.
                return;
            }
            // Leave the last column empty and wrap first.
            let (x, y) = (self.cursor.x, self.cursor.y);
            self.cut_images(y, x..x + 1);
            let mut spacer = self.cursor.pen.blank();
            if limit == self.cols() {
                spacer.flags = CellFlags::LEADING_WIDE_SPACER;
            }
            let row = grid_mut!(self).row_mut(y);
            // A wide character may end here or, at a right margin short
            // of the last column, start here.
            row.split_wide_at(x);
            row.split_wide_at(x + 1);
            *row.cell_mut(x) = spacer;
            self.wrap_line();
            if multicell {
                self.clear_multicell_for_text(width);
            }
            limit = self.right_limit();
        }
        let (x, y) = (self.cursor.x, self.cursor.y);
        let insert = self.modes.contains(TermModes::INSERT);
        if insert && multicell {
            let cut = limit.saturating_sub(width);
            self.multicell_before_shift(y, x..limit, &[x, cut, limit]);
        }
        self.cut_images(y, x..x + width);
        let pen = &self.cursor.pen;
        let row = grid_mut!(self).row_written(y);
        if insert {
            row.insert_cells(x, width, limit, &pen.blank());
        }
        row.split_wide_at(x);
        row.split_wide_at(x + width);
        let mut cell = make(pen);
        let c = cell.c;
        if width == 2 {
            cell.flags.insert(CellFlags::WIDE);
            *row.cell_mut(x + 1) = wide_spacer(&cell);
        }
        *row.cell_mut(x) = cell;
        if x + width >= limit {
            self.cursor.x = limit - 1;
            self.cursor.pending_wrap = true;
        } else {
            self.cursor.x = x + width;
        }
        self.last_char = Some(c);
    }

    /// Add `c` to the grapheme cluster in column `x` of the cursor row.
    fn append_to_cell(&mut self, x: usize, c: char, clustering: bool) {
        let y = self.cursor.y;
        let row = grid_mut!(self).row_written(y);
        let cell = row.cell_mut(x);
        let tail_len = cell.grapheme_tail().len();
        if tail_len + c.len_utf8() > MAX_GRAPHEME_TAIL {
            return;
        }
        cell.extra_mut().grapheme_tail.push(c);
        if !clustering || tail_len > 0 {
            return;
        }
        // A variation selector right after the base character can change
        // the cluster's width.
        let base = cell.c;
        let wide = cell.flags.contains(CellFlags::WIDE);
        if c == VS16 && !wide && unicode::presentation_width(base, VS16) == 2 {
            self.widen_cell(x);
        } else if c == VS15 && wide && unicode::presentation_width(base, VS15) == 1 {
            self.narrow_cell(x);
        }
    }

    /// Make the narrow cluster in column `x` (just printed, the cursor is
    /// right of it) two cells wide.
    fn widen_cell(&mut self, x: usize) {
        let y = self.cursor.y;
        let limit = if x <= self.margin_right {
            self.margin_right + 1
        } else {
            self.cols()
        };
        if x + 1 >= limit {
            // No room in this row: move the cluster to the next one.
            if !self.modes.contains(TermModes::AUTOWRAP) {
                return;
            }
            let mut spacer = self.cursor.pen.blank();
            if limit == self.cols() {
                spacer.flags = CellFlags::LEADING_WIDE_SPACER;
            }
            let row = grid_mut!(self).row_mut(y);
            let mut cell = std::mem::replace(row.cell_mut(x), spacer);
            self.cursor.x = x;
            self.cursor.pending_wrap = true;
            self.wrap_line();
            let (x, y) = (self.cursor.x, self.cursor.y);
            let limit = self.right_limit();
            let row = grid_mut!(self).row_written(y);
            row.split_wide_at(x);
            row.split_wide_at(x + 2);
            cell.flags.insert(CellFlags::WIDE);
            *row.cell_mut(x + 1) = wide_spacer(&cell);
            *row.cell_mut(x) = cell;
            self.advance_after_wide(x, limit);
            return;
        }
        if self.multicell_active() {
            // The cell the cluster grows into cannot keep a multicell
            // character.
            grid_mut!(self).nuke_multicell(y, x + 1);
        }
        let row = grid_mut!(self).row_mut(y);
        row.split_wide_at(x + 2);
        let cells = row.cells_mut();
        cells[x].flags.insert(CellFlags::WIDE);
        cells[x + 1] = wide_spacer(&cells[x]);
        self.advance_after_wide(x, limit);
    }

    fn advance_after_wide(&mut self, x: usize, limit: usize) {
        if x + 2 >= limit {
            self.cursor.x = limit - 1;
            self.cursor.pending_wrap = true;
        } else {
            self.cursor.x = x + 2;
            self.cursor.pending_wrap = false;
        }
    }

    /// Make the wide cluster in column `x` one cell wide.
    fn narrow_cell(&mut self, x: usize) {
        let y = self.cursor.y;
        let row = grid_mut!(self).row_mut(y);
        let cells = row.cells_mut();
        cells[x].flags.remove(CellFlags::WIDE);
        if let Some(spacer) = cells.get_mut(x + 1) {
            spacer.clear_text();
        }
        if self.cursor.pending_wrap && self.cursor.x == x + 1 {
            self.cursor.pending_wrap = false;
        } else if self.cursor.x == x + 2 {
            self.cursor.x = x + 1;
        }
    }

    /// Soft-wrap: mark the cursor row as continued and move to the start
    /// of the next line, scrolling if needed.
    pub(crate) fn wrap_line(&mut self) {
        let y = self.cursor.y;
        grid_mut!(self).row_mut(y).flags.insert(RowFlags::WRAPPED);
        self.index();
        self.cursor.x = self.margin_left;
    }

    /// REP: print the last graphic character `n` more times.
    ///
    /// The first repetition is printed like any character (it may join
    /// the cluster before it); the others only follow each other, so they
    /// are written a row at a time: REP costs about the same for any
    /// character, not a full `print_char` per repetition.
    pub(crate) fn repeat_last(&mut self, n: usize) {
        let Some(c) = self.last_char else {
            return;
        };
        if n == 0 {
            return;
        }
        self.print_char(c);
        let mut rest = n - 1;
        // ASCII goes through the charsets like printed text (the first
        // repetition took any single shift).
        let c = if c.is_ascii() {
            self.cursor.charsets.peek(c)
        } else {
            c
        };
        let clustering = self.modes.contains(TermModes::GRAPHEME_CLUSTERING);
        let Some(width @ 1..=2) = unicode::char_width(c, clustering) else {
            return;
        };
        let mut cell = self.cursor.pen.cell(c);
        if clustering && !c.is_ascii() && unicode::extends_cluster(c, "", c) {
            if !unicode::is_regional_indicator(c) {
                // Each one joins the cluster before it, which is full
                // after at most this many: the rest change nothing.
                for _ in 0..rest.min(MAX_GRAPHEME_TAIL) {
                    self.print_char(c);
                }
                return;
            }
            // Regional indicators pair up into flags: complete a lone one
            // before the cursor, then repeat whole flags.
            if rest > 0 && self.lone_regional_indicator_before() {
                self.print_char(c);
                rest -= 1;
            }
            cell.extra_mut().grapheme_tail.push(c);
            self.print_repeated(cell, width, rest / 2);
            if rest % 2 == 1 {
                self.print_char(c);
            }
            return;
        }
        self.print_repeated(cell, width, rest);
    }

    /// `true` if the cluster before the cursor is a single regional
    /// indicator, which the next one would join.
    fn lone_regional_indicator_before(&self) -> bool {
        self.prev_cell().is_some_and(|x| {
            let cell = &self.grid().row(self.cursor.y).cells()[x];
            unicode::is_regional_indicator(cell.c) && cell.grapheme_tail().is_empty()
        })
    }

    /// Write `cell`, whose text is `width` 1 or 2 cells wide and does not
    /// join a cluster with itself, `n` times as [`write_cell`] would one
    /// after the other, but filling whole runs of each row at once.
    ///
    /// [`write_cell`]: Terminal::write_cell
    fn print_repeated(&mut self, mut cell: Cell, width: usize, mut n: usize) {
        let autowrap = self.modes.contains(TermModes::AUTOWRAP);
        let insert = self.modes.contains(TermModes::INSERT);
        let c = cell.c;
        if width == 2 {
            cell.flags.insert(CellFlags::WIDE);
        }
        let spacer = wide_spacer(&cell);
        while n > 0 {
            if self.cursor.pending_wrap {
                if !autowrap {
                    // Each one lands on the last column, or is dropped if
                    // wide: the first one decides.
                    self.write_cell(cell, width);
                    return;
                }
                self.wrap_line();
            }
            let (x, y) = (self.cursor.x, self.cursor.y);
            let limit = self.right_limit();
            let k = n.min((limit - x) / width);
            let end = x + k * width;
            // Inserting shifts the rest of the row too.
            let touched = if insert { limit } else { end };
            if k == 0 || (self.multicell_active() && self.span_has_multicell(y, x..touched)) {
                // A wide character in the last column (it wraps, or is
                // dropped with the rest), or text over multicell
                // characters: one at a time.
                self.write_cell(cell.clone(), width);
                n -= 1;
                if k == 0 && !autowrap {
                    return;
                }
                continue;
            }
            self.cut_images(y, x..end);
            let pen = &self.cursor.pen;
            let row = grid_mut!(self).row_written(y);
            if insert {
                row.insert_cells(x, end - x, limit, &pen.blank());
            }
            row.split_wide_at(x);
            row.split_wide_at(end);
            let cells = row.cells_mut_range(x..end);
            if width == 1 {
                cells.fill(cell.clone());
            } else {
                for [head, tail] in cells.as_chunks_mut::<2>().0 {
                    *head = cell.clone();
                    *tail = spacer.clone();
                }
            }
            n -= k;
            if end >= limit {
                self.cursor.x = limit - 1;
                self.cursor.pending_wrap = true;
            } else {
                self.cursor.x = end;
            }
            self.last_char = Some(c);
        }
    }
}

/// Length of the ASCII prefix of `bytes`, checked eight bytes at a time.
#[inline]
fn ascii_prefix_len(bytes: &[u8]) -> usize {
    let (words, _) = bytes.as_chunks::<8>();
    let mut n = 0;
    for word in words {
        if u64::from_ne_bytes(*word) & 0x8080_8080_8080_8080 != 0 {
            break;
        }
        n += 8;
    }
    n + bytes[n..]
        .iter()
        .position(|b| !b.is_ascii())
        .unwrap_or(bytes.len() - n)
}

#[cfg(test)]
mod tests {
    use super::ascii_prefix_len;
    use crate::config::TermConfig;
    use crate::term::{TermSize, Terminal};

    /// Everything printing can change, for comparisons.
    fn state(t: &Terminal) -> String {
        let c = &t.cursor;
        let mut out = format!(
            "cursor {} {} {} {:?}\n",
            c.x, c.y, c.pending_wrap, t.last_char
        );
        for (line, row) in t.grid().lines() {
            out += &format!("{line} {:?} {:?}\n", row.flags(), row.cells());
        }
        out
    }

    /// REP writes whole runs of a row at once; the result must be what
    /// printing the character `n` times one at a time gives.
    #[test]
    fn rep_matches_printing_one_at_a_time() {
        let setups = [
            "",
            "\x1b[1;15H",
            "\x1b[1;20H",
            "\x1b[5;1H",
            "\x1b[?7l\x1b[1;15H",
            "\x1b[?7l\x1b[1;20H",
            "\x1b[1;1Habc\u{6f22}def\u{5b57}gh\x1b[4h\x1b[1;2H",
            "\x1b[1;1Habc\u{6f22}def\x1b[4h\x1b[?7l\x1b[1;10H",
            "\x1b[?69h\x1b[3;12s\x1b[1;10H",
            "\x1b[?69h\x1b[3;12s\x1b[4h\x1b[1;5H",
            "\x1b[?69h\x1b[3;12s\x1b[1;16H",
            "\x1b[2;4r\x1b[4;1H",
            "\x1b[?2027l",
            "\x1b[2;1H\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\x1b[2;2H",
            "\x1b[1;7H\x1b]66;s=2;AB\x07\x1b[1;1H",
            "\x1b[1;7H\x1b]66;s=2;AB\x07\x1b[4h\x1b[1;1H",
            "\x1b[1;20H\u{1F1E6}",
            "\x1b[1;19Hx",
        ];
        let chars = [
            "a",
            "\u{e9}",
            "\u{6f22}",
            "\u{1F1E6}",
            "\u{1F3FB}",
            "\u{1100}",
            "\u{0903}",
            "\x1b(0q",
            "a\x1b(0",
            "\x1b*0\x1bNq",
            "a\x1b*0\x1bN",
        ];
        let counts = [0, 1, 2, 3, 5, 18, 19, 20, 21, 39, 40, 41, 81, 200];
        let make = |input: &str| {
            let config = TermConfig {
                scrollback_lines: 8,
                ..TermConfig::default()
            };
            let mut t = Terminal::new(TermSize::new(20, 5), config);
            t.advance(input.as_bytes());
            t
        };
        for setup in setups {
            for ch in chars {
                for n in counts {
                    let input = format!("{setup}{ch}");
                    let mut fast = make(&input);
                    fast.repeat_last(n);
                    let mut slow = make(&input);
                    if let Some(c) = slow.last_char {
                        for _ in 0..n {
                            slow.print_char(c);
                        }
                    }
                    assert_eq!(state(&fast), state(&slow), "{input:?} REP {n}");
                    // What follows prints the same way too.
                    fast.advance("Z\u{301}".as_bytes());
                    slow.advance("Z\u{301}".as_bytes());
                    assert_eq!(state(&fast), state(&slow), "{input:?} REP {n}, then Z");
                }
            }
        }
    }

    /// Runs of characters that take cells of their own are written a
    /// stretch of a row at a time; the result must be what printing them
    /// one at a time gives.
    #[test]
    fn own_cell_runs_match_printing_one_at_a_time() {
        let setups = [
            "",
            "\x1b[1;15H",
            "\x1b[1;19H",
            "\x1b[1;20H",
            "\x1b[5;1H",
            "\x1b[?7l\x1b[1;15H",
            "\x1b[1;1Habc\u{6f22}def\u{5b57}gh\x1b[4h\x1b[1;2H",
            "\x1b[1;1Habc\u{6f22}def\u{5b57}gh\x1b[1;5H",
            "\x1b[1;1H\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\x1b[1;2H",
            "\x1b[?69h\x1b[3;12s\x1b[1;10H",
            "\x1b[?69h\x1b[3;12s\x1b[1;16H",
            "\x1b[2;4r\x1b[4;1H",
            "\x1b[?2027l",
            "\x1b[31;44m\x1b[1;3H",
            "\x1b[4:3m\x1b[58;5;1m",
            "\x1b[1;7H\x1b]66;s=2;AB\x07\x1b[1;1H",
            "\x1b[1;1H\u{200D}",
            "\x1b[1;1H\u{1F468}\u{200D}",
        ];
        let wide_run = "\u{6f22}".repeat(45);
        let narrow_run = "\u{20ac}".repeat(70);
        let texts = [
            "\u{17c}\u{f3}\u{142}\u{107}\u{20ac}\u{2192}\u{21d2}",
            "\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}",
            "\u{17c}\u{6f22}\u{f3}\u{5b57}\u{142}\u{6f22}\u{107}\u{5b57}\u{119}\u{6f22}\u{15b}",
            "\u{6f22}\u{301}\u{5b57}\u{e9}\u{323}",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{6f22}\u{5b57}",
            "\u{1F44D}\u{1F3FD}\u{1F600}\u{2764}\u{FE0F}\u{2764}",
            "\u{6f22}\u{85}\u{5b57}\u{200B}\u{6f22}",
            "\u{1F1F5}\u{1F1F1}\u{6f22}\u{1F1F5}",
            "\u{1200}\u{1201}\u{1202}\u{1203}\u{135D}\u{1204}",
            "\u{AC00}\u{B098}\u{B2E4}\u{B77C}\u{B9C8}\u{BC14}\u{C0AC}\u{C544}\u{C790}\u{CC28}\u{CE74}",
            "\u{1100}\u{1161}\u{11A8}\u{AC00}\u{11A8}",
            "\u{915}\u{94D}\u{937}\u{93F}\u{915}",
            &wide_run,
            &narrow_run,
        ];
        let make = |input: &str| {
            let config = TermConfig {
                scrollback_lines: 8,
                ..TermConfig::default()
            };
            let mut t = Terminal::new(TermSize::new(20, 5), config);
            t.advance(input.as_bytes());
            t
        };
        for setup in setups {
            for text in texts {
                let mut fast = make(setup);
                fast.advance(text.as_bytes());
                let mut slow = make(setup);
                for c in text.chars() {
                    slow.print_char(c);
                }
                assert_eq!(state(&fast), state(&slow), "{setup:?} then {text:?}");
                // What follows prints the same way too.
                fast.advance("Z\u{301}\u{6f22}".as_bytes());
                slow.advance("Z\u{301}\u{6f22}".as_bytes());
                assert_eq!(
                    state(&fast),
                    state(&slow),
                    "{setup:?} then {text:?}, then Z"
                );
            }
        }
    }

    #[test]
    fn ascii_prefix() {
        assert_eq!(ascii_prefix_len(b""), 0);
        assert_eq!(ascii_prefix_len(b"abc"), 3);
        for pos in 0..20 {
            let mut v = vec![b'x'; 20];
            v[pos] = 0xC3;
            assert_eq!(ascii_prefix_len(&v), pos);
        }
    }
}
