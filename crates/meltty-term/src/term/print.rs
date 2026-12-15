//! Printing text: autowrap, wide characters and grapheme clusters.
//!
//! Wrapping follows xterm: printing in the last column leaves the cursor
//! there with a pending wrap; the next printable character first moves to
//! the start of the next line (marking the row as soft-wrapped). A wide
//! character that does not fit in the last column wraps first, leaving a
//! [`LEADING_WIDE_SPACER`](CellFlags::LEADING_WIDE_SPACER) behind.

use super::{Terminal, grid_mut, wide_spacer};
use crate::cell::{Cell, CellFlags, MAX_GRAPHEME_TAIL};
use crate::modes::TermModes;
use crate::row::RowFlags;
use crate::unicode::{self, VS15, VS16};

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
                }
                rest = chars.as_str();
            }
        }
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
        let pen = &self.cursor.pen;
        let row = grid_mut!(self).row_mut(y);
        let end = x + chunk.len();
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
            let mut spacer = self.cursor.pen.blank();
            if limit == self.cols() {
                spacer.flags = CellFlags::LEADING_WIDE_SPACER;
            }
            let row = grid_mut!(self).row_mut(y);
            row.split_wide_at(x);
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
        let pen = &self.cursor.pen;
        let row = grid_mut!(self).row_mut(y);
        if insert {
            row.insert_cells(x, width, limit, &pen.blank());
        }
        row.split_wide_at(x);
        row.split_wide_at(x + width);
        let mut cell = pen.cell(c);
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
        let row = grid_mut!(self).row_mut(y);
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
            let row = grid_mut!(self).row_mut(y);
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
    pub(crate) fn repeat_last(&mut self, n: usize) {
        let Some(c) = self.last_char else {
            return;
        };
        // `n` is at most 65535 (a CSI parameter), so the work is bounded.
        if c.is_ascii() {
            let chunk = [c as u8; 256];
            let mut left = n;
            while left > 0 {
                let k = left.min(chunk.len());
                self.print_ascii(&chunk[..k]);
                left -= k;
            }
        } else {
            for _ in 0..n {
                self.print_char(c);
            }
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
