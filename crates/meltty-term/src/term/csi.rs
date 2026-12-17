//! Control sequences (`CSI … final`).
//!
//! Cursor movement honours the scroll region and left/right margins like
//! xterm: relative moves stop at a margin when they start inside it, and
//! absolute positions are relative to the margins in origin mode (DECOM).

use meltty_vt::Params;

use super::{Terminal, grid_mut};
use crate::cell::Cell;
use crate::charset::Charsets;
use crate::cursor::{CursorShape, CursorStyle};
use crate::modes::TermModes;
use crate::row::RowFlags;

/// A count parameter: default 1, and 0 also means 1.
fn count(params: &Params, i: usize) -> usize {
    usize::from(params.value_nonzero_or(i, 1))
}

/// A 1-based position parameter as a 0-based index (default 1, 0 → 1).
fn pos(params: &Params, i: usize) -> usize {
    usize::from(params.value_nonzero_or(i, 1)) - 1
}

impl Terminal {
    /// Dispatch a control sequence.
    pub(crate) fn csi(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        match (intermediates, action) {
            ([], b'@') => self.insert_blanks(count(params, 0)),
            ([], b'A') => self.cursor_up(count(params, 0)),
            ([], b'B') => self.cursor_down(count(params, 0)),
            ([], b'C') => self.cursor_forward(count(params, 0)),
            ([], b'D') => self.cursor_back(count(params, 0)),
            ([], b'E') => {
                self.cursor_down(count(params, 0));
                self.carriage_return();
            }
            ([], b'F') => {
                self.cursor_up(count(params, 0));
                self.carriage_return();
            }
            ([], b'G' | b'`') => self.set_column(pos(params, 0)),
            ([], b'H' | b'f') => self.goto_origin(pos(params, 1), pos(params, 0)),
            ([], b'I') => self.tab_forward(count(params, 0)),
            ([] | [b'?'], b'J') => self.erase_display(params.value_or(0, 0)),
            ([] | [b'?'], b'K') => self.erase_line(params.value_or(0, 0)),
            ([], b'L') => self.insert_lines(count(params, 0)),
            ([], b'M') => self.delete_lines(count(params, 0)),
            ([], b'P') => self.delete_chars(count(params, 0)),
            ([], b'S') => self.scroll_region_up(count(params, 0)),
            ([b'?'], b'S') => self.graphics_attributes(params),
            // With more parameters this is xterm's mouse highlight tracking.
            ([], b'T') if params.len() <= 1 => self.scroll_region_down(count(params, 0)),
            ([], b'X') => self.erase_chars(count(params, 0)),
            ([], b'Z') => self.tab_backward(count(params, 0)),
            ([], b'a') => {
                let right = self.origin_right();
                self.cursor.x = (self.cursor.x + count(params, 0)).min(right);
                self.cursor.pending_wrap = false;
            }
            ([], b'b') => self.repeat_last(count(params, 0)),
            ([], b'c') => self.primary_device_attributes(params),
            ([b'>'], b'c') => self.secondary_device_attributes(params),
            ([b'='], b'c') => self.tertiary_device_attributes(params),
            ([], b'd') => self.set_row(pos(params, 0)),
            ([], b'e') => {
                let bottom = self.origin_bottom();
                self.cursor.y = (self.cursor.y + count(params, 0)).min(bottom);
                self.cursor.pending_wrap = false;
            }
            ([], b'g') => match params.value_or(0, 0) {
                0 => self.tabs.clear(self.cursor.x),
                3 => self.tabs.clear_all(),
                _ => {}
            },
            ([], b'h') => self.set_ansi_modes(params, true),
            ([], b'l') => self.set_ansi_modes(params, false),
            ([b'?'], b'h') => self.set_dec_modes(params, true),
            ([b'?'], b'l') => self.set_dec_modes(params, false),
            ([b'$'], b'p') => self.report_ansi_mode(params),
            ([b'?', b'$'], b'p') => self.report_dec_mode(params),
            ([], b'm') => self.sgr(params),
            ([b'>'], b'm') => self.set_modify_keys(params),
            ([b'?'], b'm') => self.query_modify_keys(params),
            ([b'>'], b'n') => self.reset_modify_keys(params),
            ([], b'n') => self.device_status_report(params),
            ([b'?'], b'n') => self.dec_device_status_report(params),
            ([b'!'], b'p') => self.soft_reset(),
            ([b'>'], b'q') => self.report_version(params),
            ([b' '], b'q') => self.set_cursor_style(params),
            ([], b'r') => self.set_scroll_region(params),
            ([], b's') => {
                if self.modes.contains(TermModes::LEFT_RIGHT_MARGINS) {
                    self.set_lr_margins(params);
                } else if params.is_empty() {
                    // SCOSC
                    self.save_cursor();
                }
            }
            ([], b't') => self.window_ops(params),
            // SCORC (kitty keyboard sequences carry a private marker).
            ([], b'u') if params.is_empty() => self.restore_cursor(),
            ([b'>'], b'u') => self.kitty_keyboard_push(params),
            ([b'<'], b'u') => self.kitty_keyboard_pop(params),
            ([b'='], b'u') => self.kitty_keyboard_set(params),
            ([b'?'], b'u') => self.kitty_keyboard_query(),
            // DECST8C: tab stops every 8 columns.
            ([b'?'], b'W') if params.value(0) == Some(5) => self.tabs.reset(),
            _ => log::trace!(
                "unhandled CSI {:?} {:?} {:?}",
                params,
                String::from_utf8_lossy(intermediates),
                char::from(action)
            ),
        }
    }

    // ----- cursor style and soft reset ------------------------------------------------

    /// DECSCUSR (`CSI Ps SP q`): 0 restores the configured style, 1–6
    /// select blinking/steady block, underline and bar. It decides the
    /// blinking alone: mode 12 is reset.
    fn set_cursor_style(&mut self, params: &Params) {
        let style = |shape, blinking| CursorStyle { shape, blinking };
        let new = match params.value_or(0, 0) {
            0 => self.config.cursor_style,
            1 => style(CursorShape::Block, true),
            2 => style(CursorShape::Block, false),
            3 => style(CursorShape::Underline, true),
            4 => style(CursorShape::Underline, false),
            5 => style(CursorShape::Bar, true),
            6 => style(CursorShape::Bar, false),
            _ => return,
        };
        let style = self.shown_cursor_style();
        self.cursor_style = new;
        self.cursor_blink_mode = false;
        self.cursor_style_maybe_changed(style);
    }

    /// DECSTR (`CSI ! p`): soft reset. Restores the modes, margins, pen,
    /// charsets and saved cursor to their defaults without touching the
    /// screen contents or the cursor position.
    fn soft_reset(&mut self) {
        self.modes
            .insert(TermModes::SHOW_CURSOR | TermModes::AUTOWRAP);
        self.modes.remove(TermModes::INSERT | TermModes::ORIGIN);
        self.keyboard.app_cursor = false;
        self.keyboard.app_keypad = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows() - 1;
        self.margin_left = 0;
        self.margin_right = self.cols() - 1;
        self.cursor.pen = Default::default();
        self.cursor.charsets = Charsets::default();
        self.cursor.pending_wrap = false;
        if self.alt_active {
            self.saved_alt = None;
        } else {
            self.saved_primary = None;
        }
    }

    // ----- cursor movement --------------------------------------------------------

    /// CUU: stops at the top margin when starting below it.
    pub(crate) fn cursor_up(&mut self, n: usize) {
        let top = if self.cursor.y >= self.scroll_top {
            self.scroll_top
        } else {
            0
        };
        self.cursor.y = self.cursor.y.saturating_sub(n).max(top);
        self.cursor.pending_wrap = false;
    }

    /// CUD: stops at the bottom margin when starting above it.
    pub(crate) fn cursor_down(&mut self, n: usize) {
        let bottom = if self.cursor.y <= self.scroll_bottom {
            self.scroll_bottom
        } else {
            self.rows() - 1
        };
        self.cursor.y = (self.cursor.y + n).min(bottom);
        self.cursor.pending_wrap = false;
    }

    /// CUF: stops at the right margin when starting left of it.
    pub(crate) fn cursor_forward(&mut self, n: usize) {
        let right = if self.cursor.x <= self.margin_right {
            self.margin_right
        } else {
            self.cols() - 1
        };
        self.cursor.x = (self.cursor.x + n).min(right);
        self.cursor.pending_wrap = false;
    }

    /// CUB / BS: stops at the left margin when starting right of it.
    pub(crate) fn cursor_back(&mut self, n: usize) {
        let left = if self.cursor.x >= self.margin_left {
            self.margin_left
        } else {
            0
        };
        self.cursor.x = self.cursor.x.saturating_sub(n).max(left);
        self.cursor.pending_wrap = false;
    }

    /// Last column addressable in the current origin mode.
    fn origin_right(&self) -> usize {
        if self.modes.contains(TermModes::ORIGIN) {
            self.margin_right
        } else {
            self.cols() - 1
        }
    }

    /// Last row addressable in the current origin mode.
    fn origin_bottom(&self) -> usize {
        if self.modes.contains(TermModes::ORIGIN) {
            self.scroll_bottom
        } else {
            self.rows() - 1
        }
    }

    /// CUP / HVP with 0-based `col` and `row`, relative to the margins in
    /// origin mode.
    pub(crate) fn goto_origin(&mut self, col: usize, row: usize) {
        self.set_column(col);
        self.set_row(row);
    }

    /// CHA / HPA.
    fn set_column(&mut self, col: usize) {
        let left = if self.modes.contains(TermModes::ORIGIN) {
            self.margin_left
        } else {
            0
        };
        self.cursor.x = left.saturating_add(col).min(self.origin_right());
        self.cursor.pending_wrap = false;
    }

    /// VPA.
    fn set_row(&mut self, row: usize) {
        let top = if self.modes.contains(TermModes::ORIGIN) {
            self.scroll_top
        } else {
            0
        };
        self.cursor.y = top.saturating_add(row).min(self.origin_bottom());
        self.cursor.pending_wrap = false;
    }

    // ----- erasing ------------------------------------------------------------------

    /// ED. Margins do not apply. On the primary screen, `ED 2` first moves
    /// the screen's content into scrollback (so clearing the screen keeps
    /// it reachable), and `ED 3` clears the scrollback.
    fn erase_display(&mut self, mode: u16) {
        self.cursor.pending_wrap = false;
        self.multicell_before_erase_display(mode);
        let blank = self.cursor.pen.blank();
        let (x, y) = (self.cursor.x, self.cursor.y);
        let (cols, rows) = (self.cols(), self.rows());
        let alt = self.alt_active;
        match mode {
            0 => {
                self.cut_images(y, x..cols);
                self.cut_images_in(y + 1..rows, 0..cols);
                let grid = grid_mut!(self);
                let row = grid.row_mut(y);
                row.erase(x..cols, &blank);
                row.flags.remove(RowFlags::WRAPPED);
                grid.clear_rows(y + 1..rows, &blank);
            }
            1 => {
                self.cut_images_in(0..y, 0..cols);
                self.cut_images(y, 0..x + 1);
                let grid = grid_mut!(self);
                grid.clear_rows(0..y, &blank);
                grid.row_mut(y).erase(0..x + 1, &blank);
            }
            2 => {
                // Images on the screen go (kitty), before the text moves
                // into the scrollback.
                self.clear_images(self.graphics_screen(), false);
                let grid = grid_mut!(self);
                if !alt && let Some(last) = grid.last_content_row() {
                    grid.scroll_up(0, rows - 1, last + 1, &Cell::default(), true);
                }
                grid.clear_rows(0..rows, &blank);
                if !alt {
                    self.prune_images();
                }
            }
            3 => {
                self.clear_images(self.graphics_screen(), true);
                if !alt {
                    self.clear_scrollback_from_app();
                }
            }
            _ => {}
        }
    }

    /// EL. Margins do not apply.
    fn erase_line(&mut self, mode: u16) {
        self.cursor.pending_wrap = false;
        let blank = self.cursor.pen.blank();
        let (x, y) = (self.cursor.x, self.cursor.y);
        let cols = self.cols();
        let range = match mode {
            0 => x..cols,
            1 => 0..x + 1,
            2 => 0..cols,
            _ => return,
        };
        self.multicell_before_erase(y, range.clone());
        self.cut_images(y, range);
        let row = grid_mut!(self).row_mut(y);
        match mode {
            0 => {
                row.erase(x..cols, &blank);
                row.flags.remove(RowFlags::WRAPPED);
            }
            1 => row.erase(0..x + 1, &blank),
            2 => {
                row.erase(0..cols, &blank);
                row.flags.remove(RowFlags::WRAPPED);
            }
            _ => {}
        }
    }

    /// ECH: erase `n` cells from the cursor. Margins do not apply.
    fn erase_chars(&mut self, n: usize) {
        self.cursor.pending_wrap = false;
        let blank = self.cursor.pen.blank();
        let (x, y) = (self.cursor.x, self.cursor.y);
        let end = x.saturating_add(n).min(self.cols());
        self.multicell_before_erase(y, x..end);
        self.cut_images(y, x..end);
        grid_mut!(self).row_mut(y).erase(x..end, &blank);
    }

    // ----- inserting and deleting -----------------------------------------------------

    /// ICH: insert blanks at the cursor, shifting right up to the right
    /// margin.
    fn insert_blanks(&mut self, n: usize) {
        self.cursor.pending_wrap = false;
        if !self.in_lr_margins(self.cursor.x) {
            return;
        }
        let blank = self.cursor.pen.blank();
        let (x, y) = (self.cursor.x, self.cursor.y);
        let end = self.margin_right + 1;
        let cut = end - n.min(end - x);
        self.multicell_before_shift(y, x..end, &[x, cut, end]);
        grid_mut!(self).row_mut(y).insert_cells(x, n, end, &blank);
    }

    /// DCH: delete cells at the cursor, shifting left from the right
    /// margin.
    fn delete_chars(&mut self, n: usize) {
        self.cursor.pending_wrap = false;
        if !self.in_lr_margins(self.cursor.x) {
            return;
        }
        let blank = self.cursor.pen.blank();
        let (x, y) = (self.cursor.x, self.cursor.y);
        let end = self.margin_right + 1;
        let cut = x + n.min(end - x);
        self.multicell_before_shift(y, x..end, &[x, cut, end]);
        grid_mut!(self).row_mut(y).delete_cells(x, n, end, &blank);
    }

    /// `true` if the cursor is inside the scroll region and the left/right
    /// margins (where IL and DL work).
    fn cursor_in_region(&self) -> bool {
        (self.scroll_top..=self.scroll_bottom).contains(&self.cursor.y)
            && self.in_lr_margins(self.cursor.x)
    }

    /// IL: insert lines at the cursor row, within the scroll region.
    fn insert_lines(&mut self, n: usize) {
        self.cursor.pending_wrap = false;
        if !self.cursor_in_region() {
            return;
        }
        let blank = self.cursor.pen.blank();
        let (y, bottom) = (self.cursor.y, self.scroll_bottom);
        let (left, right) = (self.margin_left, self.margin_right);
        let full = self.full_width();
        if full {
            self.multicell_before_scroll_down(y, bottom, n);
        } else {
            self.multicell_before_scroll_rect(y, bottom, left..right + 1);
        }
        let grid = grid_mut!(self);
        if full {
            grid.scroll_down(y, bottom, n, &blank);
        } else {
            grid.scroll_rect_down(y, bottom, left, right, n, &blank);
        }
        self.cursor.x = self.margin_left;
    }

    /// DL: delete lines at the cursor row, within the scroll region.
    fn delete_lines(&mut self, n: usize) {
        self.cursor.pending_wrap = false;
        if !self.cursor_in_region() {
            return;
        }
        let blank = self.cursor.pen.blank();
        let (y, bottom) = (self.cursor.y, self.scroll_bottom);
        let (left, right) = (self.margin_left, self.margin_right);
        let full = self.full_width();
        if full {
            self.multicell_before_scroll_up(y, bottom, n, false);
        } else {
            self.multicell_before_scroll_rect(y, bottom, left..right + 1);
        }
        let grid = grid_mut!(self);
        if full {
            grid.scroll_up(y, bottom, n, &blank, false);
        } else {
            grid.scroll_rect_up(y, bottom, left, right, n, &blank);
        }
        self.cursor.x = self.margin_left;
    }

    // ----- scrolling ------------------------------------------------------------------

    /// Scroll the scroll region (within the left/right margins) up by
    /// `n` (SU, and IND at the bottom margin). With a full-width region at
    /// the top of the primary screen, lines go into scrollback.
    pub(crate) fn scroll_region_up(&mut self, n: usize) {
        let blank = self.cursor.pen.blank();
        let (top, bottom) = (self.scroll_top, self.scroll_bottom);
        let (left, right) = (self.margin_left, self.margin_right);
        let full = self.full_width();
        let history = !self.alt_active;
        if full {
            // At the top, lines go into the scrollback or off the edge of
            // the alternate screen.
            self.multicell_before_scroll_up(top, bottom, n, top == 0);
        } else {
            self.multicell_before_scroll_rect(top, bottom, left..right + 1);
        }
        let grid = grid_mut!(self);
        if full {
            let before = grid.screen_top_line();
            grid.scroll_up(top, bottom, n, &blank, history);
            let n = n.min(bottom + 1 - top) as i64;
            self.scroll_images(-n, before, history && top == 0);
        } else {
            grid.scroll_rect_up(top, bottom, left, right, n, &blank);
        }
    }

    /// Scroll the scroll region down by `n` (SD, and RI at the top
    /// margin).
    pub(crate) fn scroll_region_down(&mut self, n: usize) {
        let blank = self.cursor.pen.blank();
        let (top, bottom) = (self.scroll_top, self.scroll_bottom);
        let (left, right) = (self.margin_left, self.margin_right);
        let full = self.full_width();
        if full {
            self.multicell_before_scroll_down(top, bottom, n);
        } else {
            self.multicell_before_scroll_rect(top, bottom, left..right + 1);
        }
        let grid = grid_mut!(self);
        if full {
            let before = grid.screen_top_line();
            grid.scroll_down(top, bottom, n, &blank);
            let n = n.min(bottom + 1 - top) as i64;
            self.scroll_images(n, before, false);
        } else {
            grid.scroll_rect_down(top, bottom, left, right, n, &blank);
        }
    }

    // ----- margins ----------------------------------------------------------------------

    /// DECSTBM: set the scroll region and home the cursor. Regions of
    /// fewer than two lines are rejected.
    fn set_scroll_region(&mut self, params: &Params) {
        let rows = self.rows();
        let top = pos(params, 0);
        let bottom = usize::from(params.value_nonzero_or(1, u16::MAX)).min(rows) - 1;
        if top < bottom {
            self.scroll_top = top;
            self.scroll_bottom = bottom;
            self.goto_origin(0, 0);
        }
    }

    /// DECSLRM: set the left/right margins (only with DECLRMM) and home
    /// the cursor.
    fn set_lr_margins(&mut self, params: &Params) {
        let cols = self.cols();
        let left = pos(params, 0);
        let right = usize::from(params.value_nonzero_or(1, u16::MAX)).min(cols) - 1;
        if left < right {
            self.margin_left = left;
            self.margin_right = right;
            self.goto_origin(0, 0);
        }
    }
}
