//! The selection in a window: selecting with the mouse (drag, double
//! click for a word or a smart unit such as a URL, triple click for a
//! line, Alt for a block, Shift to extend, scrolling while the drag is
//! outside the pane), copying it (also on select, and to the primary
//! selection), and the keyboard actions that select (everything, the last
//! command's output). An Alt click without a drag moves the cursor
//! instead.
//!
//! The decisions are pure functions in [`crate::input::selection`] and
//! [`crate::input::smart`].

use std::time::Instant;

use meltty_input::{Key, KeyEvent, NamedKey, encode_key};
use meltty_mux::{Layout, Point as PixelPoint};
use meltty_term::{Point, Scroll, SelectionType, Side};

use super::TermWindow;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::input::mouse::{CellPos, cell_in};
use crate::input::selection::{
    AUTOSCROLL_INTERVAL, Gesture, autoscroll_lines, click_moves_cursor, cursor_steps, gesture, side,
};
use crate::input::smart;
use crate::pane::PaneId;

/// A selection being made with the mouse.
#[derive(Debug, Clone, Copy)]
pub(super) struct Selecting {
    /// The pane it is in.
    pane: PaneId,
    /// Where the button went down.
    press: Point,
    /// The unit a double click selected (first and last cell), extended
    /// by words when the pointer moves away.
    word: Option<(Point, Point)>,
    /// The cell under the pointer when it last moved, clamped to the
    /// pane.
    pos: CellPos,
    /// Released where it was pressed, it moves the cursor there (an
    /// Alt/Option click).
    moves_cursor: bool,
}

/// Scrolling while a selection drag is above or below its pane.
#[derive(Debug, Clone, Copy)]
pub(super) struct Autoscroll {
    /// Lines per step; positive scrolls up into the history.
    lines: i32,
    /// When the next step is due.
    next: Instant,
}

impl TermWindow {
    /// The focused pane's selected text, if anything is selected.
    pub fn selected_text(&self) -> Option<String> {
        let text = self.focused_pane()?.term().lock().selection_text()?;
        (!text.is_empty()).then_some(text)
    }

    /// Copy the focused pane's selection to the clipboard. Returns
    /// whether there was anything to copy.
    pub fn copy_selection(&mut self, shared: &mut Shared) -> bool {
        let Some(text) = self.selected_text() else {
            return false;
        };
        shared.clipboard.set_text(Selection::Clipboard, &text);
        true
    }

    /// Copy the focused pane's selection with its colours and styles.
    /// Returns whether there was anything to copy.
    pub fn copy_with_colors(&mut self, shared: &mut Shared) -> bool {
        let Some(styled) = self
            .focused_pane()
            .and_then(|p| crate::styled_copy::selection(&p.term().lock()))
        else {
            return false;
        };
        let text = styled.plain();
        if text.is_empty() {
            return false;
        }
        let font = &shared.settings.config.font;
        let html = styled.html(&font.family, font.size);
        let rtf = styled.rtf(&font.family, font.size);
        shared.clipboard.set_styled(&text, &html, &rtf);
        true
    }

    /// Select everything in the focused pane: the scrollback and the
    /// screen, up to the last line with text. It goes where a selection
    /// made with the mouse goes ([`Self::selection_made`]).
    pub fn select_all(&mut self, shared: &mut Shared) {
        self.update_focused(shared, |term| {
            term.select_all();
        });
        self.selection_made(self.mux.focused_pane(), shared);
    }

    /// A selection was made in `pane`: put it in the primary selection
    /// (Linux) and, with `mouse.copy_on_select`, the clipboard.
    fn selection_made(&mut self, pane: PaneId, shared: &mut Shared) {
        let text = self
            .panes
            .get(&pane)
            .and_then(|p| p.term().lock().selection_text())
            .filter(|t| !t.is_empty());
        if let Some(text) = text {
            shared.clipboard.set_text(Selection::Primary, &text);
            if shared.settings.config.mouse.copy_on_select {
                shared.clipboard.set_text(Selection::Clipboard, &text);
            }
        }
    }

    /// Select the output of the last command (OSC 133 marks) in the
    /// focused pane and scroll it into view.
    pub fn select_last_command_output(&mut self, shared: &mut Shared) {
        self.update_focused(shared, |term| {
            if term.select_last_command_output()
                && let Some(range) = term.selection_range()
            {
                term.reveal_line(range.start.line);
            }
        });
    }

    /// The left button went down on `pos` of `pane` (which takes no mouse
    /// reports): start, or with Shift extend, a selection.
    pub(super) fn selection_press(&mut self, pane: PaneId, pos: CellPos) {
        let mods = self.mouse_mods();
        let cell_width = self.fonts.metrics().cell_width;
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let mut term = p.term().lock();
        let point = term.viewport_point(pos.col as usize, pos.row as usize);
        let side = side(pos.x, cell_width);
        let clicks = self.pointer.clicks.press(Instant::now(), pane, point);
        let moves_cursor = click_moves_cursor(clicks, mods);
        let mut word = None;
        match gesture(clicks, mods, term.selection().is_some()) {
            Gesture::Start(ty) => term.start_selection(ty, point, side),
            Gesture::Extend => term.update_selection(point, side),
            Gesture::Word => match smart::unit_at(&term, point) {
                Some((start, end)) => {
                    term.select(SelectionType::Simple, start, end);
                    word = Some((start, end));
                }
                None => {
                    term.start_selection(SelectionType::Semantic, point, side);
                    word = term.selection_range().map(|r| (r.start, r.end));
                }
            },
        }
        drop(term);
        self.pointer.selecting = Some(Selecting {
            pane,
            press: point,
            word,
            pos,
            moves_cursor,
        });
        self.window.request_redraw();
    }

    /// The pointer moved to `point` while selecting: move the selection's
    /// end there, and scroll while it is above or below the pane.
    pub(super) fn selection_drag(&mut self, layout: &Layout<PaneId>, point: PixelPoint) {
        let Some(selecting) = self.pointer.selecting else {
            return;
        };
        let cell = self.cell_size();
        let (Some(pos), Some(place)) = (
            cell_in(layout, selecting.pane, point, cell),
            layout.pane(selecting.pane),
        ) else {
            return;
        };
        let top = place.content.y;
        let bottom = top.saturating_add((u32::from(place.rows) * cell.height) as i32);
        let lines = autoscroll_lines(point.y, top, bottom, cell.height);
        self.pointer.autoscroll = (lines != 0).then(|| Autoscroll {
            lines,
            next: self
                .pointer
                .autoscroll
                .map_or(Instant::now() + AUTOSCROLL_INTERVAL, |a| a.next),
        });
        self.extend_selection(pos);
    }

    /// Move the end of the selection being made to `pos`.
    fn extend_selection(&mut self, pos: CellPos) {
        let Some(selecting) = self.pointer.selecting.as_mut() else {
            return;
        };
        selecting.pos = pos;
        let selecting = *selecting;
        let cell_width = self.fonts.metrics().cell_width;
        let Some(p) = self.panes.get(&selecting.pane) else {
            return;
        };
        let mut term = p.term().lock();
        let point = term.viewport_point(pos.col as usize, pos.row as usize);
        match selecting.word {
            // A double-clicked unit (a URL, a path) stays whole; the other
            // end moves by words.
            Some((start, end)) if point != selecting.press => {
                if point >= start {
                    term.start_selection(SelectionType::Semantic, start, Side::Left);
                    term.update_selection(point.max(end), Side::Right);
                } else {
                    term.start_selection(SelectionType::Semantic, end, Side::Right);
                    term.update_selection(point, Side::Left);
                }
            }
            Some(_) => {}
            None => term.update_selection(point, side(pos.x, cell_width)),
        }
        drop(term);
        self.window.request_redraw();
    }

    /// The left button went up: the selection is made
    /// ([`Self::selection_made`]).
    pub(super) fn selection_release(&mut self, shared: &mut Shared) {
        self.pointer.autoscroll = None;
        let Some(selecting) = self.pointer.selecting.take() else {
            return;
        };
        if selecting.moves_cursor && self.move_cursor_to_click(&selecting) {
            return;
        }
        self.selection_made(selecting.pane, shared);
    }

    /// An Alt/Option click released where it was pressed: drop the empty
    /// block selection it started and move the cursor to the click with
    /// arrow keys, as iTerm2 does, when the click is on the cursor's line.
    /// Returns whether the click was released in place (not a drag).
    fn move_cursor_to_click(&mut self, selecting: &Selecting) -> bool {
        let Some(p) = self.panes.get(&selecting.pane) else {
            return false;
        };
        let mut bytes = Vec::new();
        {
            let mut term = p.term().lock();
            let pos = selecting.pos;
            if term.viewport_point(pos.col as usize, pos.row as usize) != selecting.press {
                return false;
            }
            term.clear_selection();
            let c = term.cursor();
            let col = if c.pending_wrap { c.col + 1 } else { c.col };
            let cursor = Point::new(term.grid().screen_top_line() + c.row as u64, col);
            let input = term
                .current_command()
                .filter(|command| command.output.is_none())
                .and_then(|command| command.input);
            let steps = cursor_steps(term.grid(), cursor, selecting.press, input).unwrap_or(0);
            let arrow = if steps < 0 {
                NamedKey::ArrowLeft
            } else {
                NamedKey::ArrowRight
            };
            let key = KeyEvent {
                key: Key::Named(arrow),
                ..KeyEvent::default()
            };
            let modes = term.keyboard_modes();
            for _ in 0..steps.unsigned_abs() {
                encode_key(&key, &modes, &mut bytes);
            }
        }
        if !bytes.is_empty() {
            p.write(bytes);
        }
        self.window.request_redraw();
        true
    }

    /// When the selection drag scrolls next, if it does.
    pub(super) fn autoscroll_deadline(&self) -> Option<Instant> {
        self.pointer.autoscroll.map(|a| a.next)
    }

    /// Scroll a step while a selection drag is outside its pane, and move
    /// the selection's end with the text.
    pub(super) fn autoscroll(&mut self, now: Instant) {
        let (Some(autoscroll), Some(selecting)) = (self.pointer.autoscroll, self.pointer.selecting)
        else {
            self.pointer.autoscroll = None;
            return;
        };
        if autoscroll.next > now {
            return;
        }
        let scrolled = self.panes.get(&selecting.pane).is_some_and(|p| {
            p.term()
                .lock()
                .scroll_display(Scroll::Delta(autoscroll.lines as isize))
        });
        if !scrolled {
            // At the end of the history or the bottom: the next move
            // starts again.
            self.pointer.autoscroll = None;
            return;
        }
        self.pointer.autoscroll = Some(Autoscroll {
            next: now + AUTOSCROLL_INTERVAL,
            ..autoscroll
        });
        self.extend_selection(selecting.pos);
    }
}
