//! C0 controls and `ESC` sequences.

use super::{Cursor, SavedCursor, Terminal, grid_mut};
use crate::cell::Cell;
use crate::charset::Charset;
use crate::event::TermEvent;
use crate::modes::TermModes;

impl Terminal {
    /// Execute a C0 control.
    pub(crate) fn execute_c0(&mut self, byte: u8) {
        match byte {
            0x07 => self.push_event(TermEvent::Bell),
            0x08 => self.backspace(),
            0x09 => self.tab_forward(1),
            0x0A..=0x0C => {
                self.index();
                if self.modes.contains(TermModes::LINE_FEED_NEW_LINE) {
                    self.carriage_return();
                }
            }
            0x0D => self.carriage_return(),
            // SO: invoke G1 into GL.
            0x0E => self.cursor.charsets.invoke(1),
            // SI: invoke G0 into GL.
            0x0F => self.cursor.charsets.invoke(0),
            _ => {}
        }
    }

    /// Dispatch `ESC intermediates final`.
    pub(crate) fn esc(&mut self, intermediates: &[u8], byte: u8) {
        match (intermediates, byte) {
            ([], b'7') => self.save_cursor(),
            ([], b'8') => self.restore_cursor(),
            ([], b'D') => self.index(),
            ([], b'E') => {
                self.index();
                self.carriage_return();
            }
            ([], b'H') => self.tabs.set(self.cursor.x),
            ([], b'M') => self.reverse_index(),
            ([], b'c') => self.reset(),
            ([], b'=') => self.keyboard.app_keypad = true,
            ([], b'>') => self.keyboard.app_keypad = false,
            ([], b'N') => self.cursor.charsets.single_shift(2),
            ([], b'O') => self.cursor.charsets.single_shift(3),
            ([], b'n') => self.cursor.charsets.invoke(2),
            ([], b'o') => self.cursor.charsets.invoke(3),
            // ST on its own (the end of an ignored string): nothing to do.
            ([], b'\\') => {}
            ([b'('], f) => self
                .cursor
                .charsets
                .designate(0, Charset::from_designator(f)),
            ([b')' | b'-'], f) => self
                .cursor
                .charsets
                .designate(1, Charset::from_designator(f)),
            ([b'*' | b'.'], f) => self
                .cursor
                .charsets
                .designate(2, Charset::from_designator(f)),
            ([b'+' | b'/'], f) => self
                .cursor
                .charsets
                .designate(3, Charset::from_designator(f)),
            ([b'#'], b'8') => self.screen_alignment_test(),
            _ => log::trace!(
                "unhandled ESC {:?} {:?}",
                String::from_utf8_lossy(intermediates),
                char::from(byte)
            ),
        }
    }

    /// LF / IND: move down one line, scrolling at the bottom margin.
    pub(crate) fn index(&mut self) {
        self.cursor.pending_wrap = false;
        let y = self.cursor.y;
        if y == self.scroll_bottom {
            if self.in_lr_margins(self.cursor.x) {
                self.scroll_region_up(1);
            }
        } else if y + 1 < self.rows() {
            self.cursor.y += 1;
        }
    }

    /// RI: move up one line, scrolling down at the top margin.
    pub(crate) fn reverse_index(&mut self) {
        self.cursor.pending_wrap = false;
        let y = self.cursor.y;
        if y == self.scroll_top {
            if self.in_lr_margins(self.cursor.x) {
                self.scroll_region_down(1);
            }
        } else if y > 0 {
            self.cursor.y -= 1;
        }
    }

    /// CR: to the left margin (or column 0 when left of it).
    pub(crate) fn carriage_return(&mut self) {
        self.cursor.pending_wrap = false;
        self.cursor.x =
            if self.cursor.x >= self.margin_left || self.modes.contains(TermModes::ORIGIN) {
                self.margin_left
            } else {
                0
            };
    }

    /// BS: one column left, stopping at the left margin. From a pending
    /// wrap it moves left of the last column, like xterm.
    fn backspace(&mut self) {
        self.cursor_back(1);
    }

    /// HT / CHT: forward `n` tab stops, stopping at the right margin.
    pub(crate) fn tab_forward(&mut self, n: usize) {
        let limit = self.right_limit() - 1;
        for _ in 0..n {
            if self.cursor.x >= limit {
                break;
            }
            self.cursor.x = self.tabs.next(self.cursor.x, limit);
            self.cursor.pending_wrap = false;
        }
    }

    /// CBT: back `n` tab stops, stopping at the left margin.
    pub(crate) fn tab_backward(&mut self, n: usize) {
        let limit = if self.cursor.x >= self.margin_left {
            self.margin_left
        } else {
            0
        };
        for _ in 0..n {
            if self.cursor.x <= limit {
                break;
            }
            self.cursor.x = self.tabs.prev(self.cursor.x, limit);
            self.cursor.pending_wrap = false;
        }
    }

    /// DECSC: save cursor position, pen, charsets, origin mode and pending
    /// wrap, per screen.
    pub(crate) fn save_cursor(&mut self) {
        let saved = SavedCursor {
            cursor: self.cursor.clone(),
            origin: self.modes.contains(TermModes::ORIGIN),
        };
        if self.alt_active {
            self.saved_alt = Some(saved);
        } else {
            self.saved_primary = Some(saved);
        }
    }

    /// DECRC: restore what DECSC saved; without a saved state, home the
    /// cursor and reset the pen, charsets and origin mode.
    pub(crate) fn restore_cursor(&mut self) {
        let saved = if self.alt_active {
            self.saved_alt.clone()
        } else {
            self.saved_primary.clone()
        };
        let saved = saved.unwrap_or(SavedCursor {
            cursor: Cursor::default(),
            origin: false,
        });
        self.cursor = saved.cursor;
        self.cursor.x = self.cursor.x.min(self.cols() - 1);
        self.cursor.y = self.cursor.y.min(self.rows() - 1);
        if self.cursor.x != self.cols() - 1 {
            self.cursor.pending_wrap = false;
        }
        self.modes.set(TermModes::ORIGIN, saved.origin);
    }

    /// DECALN: fill the screen with `E`, reset the margins, home the
    /// cursor.
    fn screen_alignment_test(&mut self) {
        let cols = self.cols();
        let rows = self.rows();
        let e = Cell {
            c: 'E',
            ..Cell::default()
        };
        self.multicell_before_clear_rows(0..rows);
        let grid = grid_mut!(self);
        for y in 0..rows {
            grid.row_mut(y).reset(cols, &e);
        }
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.margin_left = 0;
        self.margin_right = cols - 1;
        self.cursor.x = 0;
        self.cursor.y = 0;
        self.cursor.pending_wrap = false;
    }
}
