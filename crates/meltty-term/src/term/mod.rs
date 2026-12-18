//! The terminal: grids, cursor, modes and the escape sequence handlers.
//!
//! [`Terminal`] owns a [`Parser`] and implements [`Perform`]: bytes from
//! the PTY go into [`Terminal::advance`], and the handlers in the
//! submodules update the grid. Handler modules by sequence family:
//!
//! - `print`: text, wrapping, wide characters, grapheme clusters.
//! - `control`: C0 controls and `ESC` sequences.
//! - `csi`: control sequences (cursor, editing, scrolling, margins).
//! - `sgr`: graphic rendition (colours and attributes of new text).
//! - `mode`: SM/RM, DECSET/DECRST, DECRQM and the alternate screen.
//! - `report`: queries answered with replies (DA, DSR, XTVERSION, XTWINOPS).
//! - `keyboard`: kitty keyboard flag stacks and XTMODKEYS.
//! - `text_size`: kitty text sizing (OSC 66), and `multicell`: the
//!   rules that keep its multicell characters whole.
//! - `osc`, `dcs`, `apc`: string sequences (extension points).
//! - `graphics`: inline images (sixel) placed at the cursor.

mod apc;
mod control;
mod csi;
mod dcs;
mod graphics;
mod keyboard;
mod mode;
mod multicell;
mod osc;
mod print;
mod report;
mod selection;
mod sgr;
mod text_size;

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use meltty_input::{KeyboardModes, MouseModes};
use meltty_vt::{Params, Parser, ParserConfig, Perform};

use crate::cell::{Cell, CellExtra, CellFlags, OwnedCell, UnderlineStyle};
use crate::charset::Charsets;
use crate::color::{Color, Palette, Rgb};
use crate::command::CommandInfo;
use crate::config::TermConfig;
use crate::cursor::{CursorState, CursorStyle};
use crate::event::{Progress, TermEvent, WorkingDirectory};
use crate::graphics::{DecodedImage, Done, Graphics, ImageDecode, ImageRoom, Screen};
use crate::grid::{Grid, GridCursor, Scroll};
use crate::hyperlink::HyperlinkTable;
use crate::modes::{ColorScheme, TermModes};
use crate::point::Point;
use crate::pointer::PointerShape;
use crate::tabs::TabStops;
use keyboard::KittyFlagStack;

/// Terminal dimensions: cells, and the pixel size of one cell (needed for
/// pixel-based size reports and graphics; 0 if unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TermSize {
    /// Columns (at least 2).
    pub cols: u16,
    /// Rows (at least 1).
    pub rows: u16,
    /// Width of a cell in physical pixels.
    pub cell_width: u16,
    /// Height of a cell in physical pixels.
    pub cell_height: u16,
}

impl TermSize {
    /// A size with unknown cell pixel dimensions.
    pub fn new(cols: u16, rows: u16) -> TermSize {
        TermSize {
            cols,
            rows,
            cell_width: 0,
            cell_height: 0,
        }
    }

    /// The size with `cols >= 2` and `rows >= 1`.
    fn clamped(self) -> TermSize {
        TermSize {
            cols: self.cols.max(2),
            rows: self.rows.max(1),
            ..self
        }
    }
}

/// The attributes new text is written with (SGR state).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Pen {
    pub fg: Color,
    pub bg: Color,
    pub flags: CellFlags,
    pub underline: UnderlineStyle,
    /// Underline colour and hyperlink, shared with every cell written.
    pub extra: Option<Arc<CellExtra>>,
}

impl Pen {
    /// A cell showing `c` with this pen, without the pen's extra data
    /// (see [`owned_cell`](Pen::owned_cell)).
    #[inline]
    pub fn cell(&self, c: char) -> Cell {
        Cell {
            c,
            fg: self.fg,
            bg: self.bg,
            flags: self.flags,
            underline: self.underline,
            ..Cell::default()
        }
    }

    /// A cell showing `c` with this pen, with its extra data.
    #[inline]
    pub fn owned_cell(&self, c: char) -> OwnedCell {
        OwnedCell::new(self.cell(c), self.extra.clone())
    }

    /// An erased cell: only the background colour is kept (background
    /// colour erase, like xterm and kitty).
    #[inline]
    pub fn blank(&self) -> Cell {
        Cell::blank(self.bg)
    }
}

/// The right half of the wide character `cell`.
pub(crate) fn wide_spacer(cell: &Cell) -> Cell {
    Cell {
        c: ' ',
        fg: cell.fg,
        bg: cell.bg,
        flags: (cell.flags - CellFlags::WIDE) | CellFlags::WIDE_SPACER,
        underline: cell.underline,
        has_extra: false,
    }
}

/// Cursor position and the state DECSC saves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub x: usize,
    /// Screen row.
    pub y: usize,
    /// The last column was written; the next printable character wraps
    /// first (if DECAWM is set).
    pub pending_wrap: bool,
    pub pen: Pen,
    pub charsets: Charsets,
}

impl Cursor {
    fn grid_cursor(&self) -> GridCursor {
        GridCursor {
            x: self.x,
            y: self.y,
            pending_wrap: self.pending_wrap,
        }
    }

    fn set_grid_cursor(&mut self, c: GridCursor) {
        self.x = c.x;
        self.y = c.y;
        self.pending_wrap = c.pending_wrap;
    }
}

/// Keep a saved cursor inside a `cols` × `rows` screen.
fn clamp_saved(saved: &mut Option<SavedCursor>, cols: usize, rows: usize) {
    if let Some(s) = saved {
        if s.cursor.x >= cols {
            s.cursor.x = cols - 1;
            s.cursor.pending_wrap = false;
        }
        s.cursor.y = s.cursor.y.min(rows - 1);
    }
}

/// What DECSC saves (per screen).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SavedCursor {
    pub cursor: Cursor,
    pub origin: bool,
}

/// Most events kept in the queue; further events are dropped (the owner
/// is expected to drain after every `advance`).
const MAX_EVENTS: usize = 4096;
/// Most reply bytes kept in one `PtyWrite`.
const MAX_REPLY_BYTES: usize = 1 << 20;

/// The active grid, as a mutable place expression on disjoint fields (so
/// the pen and cursor can be borrowed at the same time).
macro_rules! grid_mut {
    ($t:expr) => {
        if $t.alt_active {
            &mut $t.alternate
        } else {
            &mut $t.primary
        }
    };
}
pub(crate) use grid_mut;

/// A terminal emulator: feed it PTY output, read its grid.
///
/// Typical use from a PTY reader thread:
///
/// ```
/// use meltty_term::{TermConfig, TermEvent, TermSize, Terminal};
///
/// let mut term = Terminal::new(TermSize::new(80, 24), TermConfig::default());
/// term.advance(b"\x1b[1;32mhello\x1b[0m\r\n");
/// for event in term.drain_events() {
///     if let TermEvent::PtyWrite(bytes) = event {
///         // write `bytes` back to the PTY
///         let _ = bytes;
///     }
/// }
/// assert_eq!(term.grid().screen_row(0).unwrap().text(), "hello");
/// ```
pub struct Terminal {
    parser: Parser,
    config: TermConfig,
    size: TermSize,
    primary: Grid,
    alternate: Grid,
    alt_active: bool,
    cursor: Cursor,
    /// DECSC state of the primary and alternate screens.
    saved_primary: Option<SavedCursor>,
    saved_alt: Option<SavedCursor>,
    modes: TermModes,
    keyboard: KeyboardModes,
    /// kitty keyboard flag stacks of the primary and alternate screens.
    kitty_primary: KittyFlagStack,
    kitty_alt: KittyFlagStack,
    mouse: MouseModes,
    /// Cursor shape and blinking: the configured style, or the one the
    /// application chose with DECSCUSR.
    cursor_style: CursorStyle,
    /// Mode 12 (AT&T 610 blinking cursor): the cursor also blinks while
    /// it is set. It is ORed with `cursor_style` (xterm with
    /// `cursorBlinkXOR: false`), so resetting it never stops a blink the
    /// config or DECSCUSR asked for: terminfo's `cnorm` (`CSI ? 12 l
    /// CSI ? 25 h`, sent by vim and curses programs) keeps a configured
    /// blink.
    cursor_blink_mode: bool,
    /// Scroll region, inclusive screen rows.
    scroll_top: usize,
    scroll_bottom: usize,
    /// Left/right margins, inclusive columns.
    margin_left: usize,
    margin_right: usize,
    tabs: TabStops,
    palette: Palette,
    events: Vec<TermEvent>,
    /// Incremented by every mutating call; stamped on modified rows.
    generation: u64,
    /// Seconds since the Unix epoch stamped on rows text is written to
    /// ([`Row::time`](crate::Row::time)): the clock when the output being
    /// parsed arrived.
    write_time: u32,
    /// A fixed time for `write_time` instead of the clock (tests).
    fixed_time: Option<u32>,
    /// Incremented when everything must be redrawn (resize, screen switch,
    /// palette or reverse video change, reset).
    damage_epoch: u64,
    /// Incremented when line numbers may stop naming the lines they named
    /// (resize, reset).
    lines_epoch: u64,
    /// The last printed graphic character (for REP).
    last_char: Option<char>,
    /// Start of the synchronized update in progress (mode 2026).
    sync_since: Option<Instant>,
    /// Desktop colour scheme, for mode 2031 reports.
    color_scheme: ColorScheme,
    /// Window title (set by OSC 0/2); `None` is the default title.
    title: Option<String>,
    /// Icon name (set by OSC 0/1); `None` is the default.
    icon_name: Option<String>,
    /// Titles saved by XTWINOPS 22.
    title_stack: Vec<Option<String>>,
    /// Icon names saved by XTWINOPS 22.
    icon_stack: Vec<Option<String>>,
    /// The shell's working directory (OSC 7).
    cwd: Option<WorkingDirectory>,
    /// OSC 8 hyperlinks referred to by cells.
    hyperlinks: HyperlinkTable,
    /// Progress reported with OSC 9;4.
    progress: Option<Progress>,
    /// Where the cursor was when progress was last reported.
    progress_at: Option<Point>,
    /// Colour of the tab showing the terminal (OSC 6, OSC 1337).
    tab_color: Option<Rgb>,
    /// OSC 99 notifications still arriving in chunks.
    pending_notifications: Vec<osc::PendingNotification>,
    /// OSC 22 pointer shape stacks of the primary and alternate screens.
    pointer_primary: Vec<PointerShape>,
    pointer_alt: Vec<PointerShape>,
    /// The shell command in progress and the finished ones, oldest
    /// first, at most [`MAX_FINISHED_COMMANDS`](crate::command::MAX_FINISHED_COMMANDS)
    /// (OSC 133).
    command: Option<CommandInfo>,
    finished: VecDeque<CommandInfo>,
    /// OSC 1337 user variables.
    user_vars: BTreeMap<String, String>,
    /// Host from OSC 1337 `RemoteHost`, for `CurrentDir`.
    remote_host: Option<String>,
    /// The current selection.
    selection: Option<selection::ActiveSelection>,
    /// The DCS being received, and its data (capped).
    dcs_kind: dcs::DcsKind,
    dcs_buf: Vec<u8>,
    dcs_overflow: bool,
    /// Images and their placements (kitty graphics protocol).
    graphics: Graphics,
    /// An image file that arrived and is not decoded yet: the parser
    /// pauses for it (see [`Terminal::advance_until_image`]).
    pending_image: Option<ImageDecode>,
}

impl Terminal {
    /// A terminal of `size` with `config`.
    pub fn new(size: TermSize, config: TermConfig) -> Terminal {
        let size = size.clamped();
        let cols = usize::from(size.cols);
        let rows = usize::from(size.rows);
        let parser = Parser::with_config(parser_config(&config));
        let mut term = Terminal {
            parser,
            primary: Grid::new(cols, rows, config.scrollback_lines),
            alternate: Grid::new(cols, rows, 0),
            alt_active: false,
            cursor: Cursor::default(),
            saved_primary: None,
            saved_alt: None,
            modes: TermModes::empty(),
            keyboard: KeyboardModes::default(),
            kitty_primary: KittyFlagStack::default(),
            kitty_alt: KittyFlagStack::default(),
            mouse: MouseModes::default(),
            cursor_style: config.cursor_style,
            cursor_blink_mode: false,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            margin_left: 0,
            margin_right: cols - 1,
            tabs: TabStops::new(cols),
            palette: config.palette.clone(),
            events: Vec::new(),
            generation: 0,
            write_time: 0,
            fixed_time: None,
            damage_epoch: 0,
            lines_epoch: 0,
            last_char: None,
            sync_since: None,
            color_scheme: ColorScheme::default(),
            title: None,
            icon_name: None,
            title_stack: Vec::new(),
            icon_stack: Vec::new(),
            cwd: None,
            hyperlinks: HyperlinkTable::default(),
            progress: None,
            progress_at: None,
            tab_color: None,
            pending_notifications: Vec::new(),
            pointer_primary: Vec::new(),
            pointer_alt: Vec::new(),
            command: None,
            user_vars: BTreeMap::new(),
            remote_host: None,
            selection: None,
            dcs_kind: dcs::DcsKind::Ignore,
            dcs_buf: Vec::new(),
            dcs_overflow: false,
            graphics: Graphics::new(config.image_memory_limit),
            pending_image: None,
            size,
            config,
            finished: VecDeque::new(),
        };
        term.reset_state();
        term
    }

    /// Reset everything except the size, the config and the event queue
    /// to the power-on state.
    fn reset_state(&mut self) {
        let cols = self.cols();
        let rows = self.rows();
        self.primary = Grid::new(cols, rows, self.config.scrollback_lines);
        self.alternate = Grid::new(cols, rows, 0);
        self.alt_active = false;
        self.cursor = Cursor::default();
        self.saved_primary = None;
        self.saved_alt = None;
        self.modes = TermModes::AUTOWRAP | TermModes::SHOW_CURSOR;
        self.modes.set(
            TermModes::GRAPHEME_CLUSTERING,
            self.config.grapheme_clustering,
        );
        self.keyboard = KeyboardModes::default();
        self.kitty_primary = KittyFlagStack::default();
        self.kitty_alt = KittyFlagStack::default();
        self.mouse = MouseModes {
            alternate_scroll: self.config.alternate_scroll,
            ..MouseModes::default()
        };
        self.cursor_style = self.config.cursor_style;
        self.cursor_blink_mode = false;
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.margin_left = 0;
        self.margin_right = cols - 1;
        self.tabs = TabStops::new(cols);
        self.palette = self.config.palette.clone();
        self.last_char = None;
        self.sync_since = None;
        self.title_stack.clear();
        self.icon_stack.clear();
        self.hyperlinks.clear();
        self.pending_notifications.clear();
        self.pointer_primary.clear();
        self.pointer_alt.clear();
        self.command = None;
        self.finished.clear();
        self.selection = None;
        self.graphics.hard_reset();
        self.damage_epoch += 1;
        self.lines_epoch += 1;
        self.set_generation();
        self.set_write_time(self.write_time);
    }

    /// Process bytes read from the PTY.
    ///
    /// Image files are decoded on the way. To decode them without
    /// holding a lock on the terminal, use
    /// [`advance_until_image`](Terminal::advance_until_image) instead.
    pub fn advance(&mut self, mut bytes: &[u8]) {
        loop {
            let (consumed, image) = self.advance_until_image(bytes);
            let Some(image) = image else {
                debug_assert_eq!(consumed, bytes.len());
                return;
            };
            let decoded = image.decode(|room| self.make_image_room(room));
            self.finish_image(decoded);
            bytes = &bytes[consumed..];
        }
    }

    /// Process bytes read from the PTY up to the end of a sequence that
    /// carries an image file to decode (an iTerm2 file, a kitty graphics
    /// transmission). Returns how many bytes were consumed (all of them
    /// if no image file ended) and the image file.
    ///
    /// Decode the image with [`ImageDecode::decode`], which can take tens
    /// of milliseconds, without holding a lock on the terminal (taking it
    /// only for [`make_image_room`](Terminal::make_image_room)), give the
    /// result to [`finish_image`](Terminal::finish_image), then pass the
    /// rest of the bytes again. Changes made to the terminal in between
    /// (a resize) apply before the image, as if they had happened just
    /// before its sequence ended.
    pub fn advance_until_image(&mut self, bytes: &[u8]) -> (usize, Option<ImageDecode>) {
        self.begin_update();
        self.set_write_time(self.fixed_time.unwrap_or_else(unix_time));
        let mut parser = std::mem::take(&mut self.parser);
        let consumed = parser.advance_until_paused(self, bytes);
        self.parser = parser;
        self.check_selection();
        (consumed, self.pending_image.take())
    }

    /// Make room in the image memory quota for pixels an [`ImageDecode`]
    /// is about to decode, evicting images if needed. `false`, evicting
    /// nothing, if they do not fit even without any image.
    pub fn make_image_room(&mut self, room: ImageRoom) -> bool {
        self.graphics.make_room(room.bytes, room.held, room.keep)
    }

    /// Show (or store, or answer for) an image file that
    /// [`advance_until_image`](Terminal::advance_until_image) stopped
    /// for, decoded, as its sequence would have.
    pub fn finish_image(&mut self, image: DecodedImage) {
        self.begin_update();
        match image.0 {
            Done::Iterm { args, image } => {
                if let Some(image) = image
                    && self.graphics.enabled()
                {
                    self.place_iterm(&args, image);
                }
            }
            Done::Kitty(done) => {
                if self.graphics.enabled() {
                    self.finish_kitty(*done);
                }
            }
        }
        self.check_selection();
    }

    /// Start a mutation: bump the generation stamped on modified rows.
    fn begin_update(&mut self) {
        self.generation += 1;
        self.set_generation();
    }

    fn set_generation(&mut self) {
        self.primary.set_generation(self.generation);
        self.alternate.set_generation(self.generation);
    }

    /// Stamp rows text is written to with `time` from now on.
    fn set_write_time(&mut self, time: u32) {
        self.write_time = time;
        self.primary.set_write_time(time);
        self.alternate.set_write_time(time);
    }

    /// Stamp rows text is written to with `time` (seconds since the Unix
    /// epoch) instead of the clock's time, or with the clock's again
    /// (`None`). For tests and reproducible snapshots.
    pub fn set_fixed_time(&mut self, time: Option<u32>) {
        self.fixed_time = time;
        if let Some(time) = time {
            self.set_write_time(time);
        }
    }

    /// Full reset (RIS), as if the terminal was just created. Pending
    /// events are kept.
    pub fn reset(&mut self) {
        self.begin_update();
        let was_alt = self.alt_active;
        let mouse = self.mouse;
        let style = self.shown_cursor_style();
        let pointer = self.pointer_shape();
        let colors_changed = self.palette != self.config.palette;
        self.reset_state();
        self.set_progress(None);
        self.pointer_shape_maybe_changed(pointer);
        if colors_changed {
            self.push_event(TermEvent::ColorsChanged);
        }
        if was_alt {
            self.push_event(TermEvent::AlternateScreen(false));
        }
        if mouse != self.mouse {
            self.push_event(TermEvent::MouseModesChanged(self.mouse));
        }
        self.cursor_style_maybe_changed(style);
    }

    /// Resize the terminal (and tell it the cell size in pixels, used for
    /// size reports and graphics).
    ///
    /// The primary screen is reflowed: soft-wrapped lines rejoin and wrap
    /// at the new width, and the cursor stays on the same text. The
    /// alternate screen is truncated or extended. The scroll region and
    /// margins are reset. With mode 2048 enabled, the application gets an
    /// in-band size report.
    pub fn resize(&mut self, size: TermSize) {
        let size = size.clamped();
        if size == self.size {
            return;
        }
        self.begin_update();
        let old = self.size;
        self.size = size;
        if (size.cols, size.rows) != (old.cols, old.rows) {
            self.resize_grids();
        }
        if self.modes.contains(TermModes::IN_BAND_RESIZE) {
            self.report_in_band_size();
        }
    }

    fn resize_grids(&mut self) {
        let (cols, rows) = (self.cols(), self.rows());
        // Points kept on a screen move with their text: command marks on
        // the primary screen, then the selection on the active one.
        let mut primary_anchors: Vec<Option<Point>> = self
            .command
            .iter()
            .chain(&self.finished)
            .flat_map(|c| [c.prompt, c.input, c.output, c.end])
            .collect();
        let command_anchors = primary_anchors.len();
        let mut alt_anchors = Vec::new();
        if self.alt_active {
            alt_anchors = self.selection_anchors();
        } else {
            primary_anchors.extend(self.selection_anchors());
        }
        // Image placements move with the start of their line, after the
        // others.
        let (image_lines, image_anchors) = self.image_anchors();
        let first_image_anchor = primary_anchors.len();
        primary_anchors.extend(image_anchors);
        let reflowed = cols != self.primary.cols();
        let top_before = self.primary.screen_top_line();
        let mut live = self.cursor.grid_cursor();
        // The primary screen's cursor row before and after.
        let (y_before, y_after);
        if self.alt_active {
            // The primary screen's cursor is the one 1049 saved, if any.
            let mut primary = self
                .saved_primary
                .as_ref()
                .map_or(live, |s| s.cursor.grid_cursor());
            y_before = primary.y;
            self.primary
                .resize(cols, rows, true, &mut primary, &mut primary_anchors);
            y_after = primary.y;
            if let Some(saved) = &mut self.saved_primary {
                saved.cursor.set_grid_cursor(primary);
            }
            self.alternate
                .resize(cols, rows, false, &mut live, &mut alt_anchors);
            clamp_saved(&mut self.saved_alt, cols, rows);
        } else {
            y_before = live.y;
            self.primary
                .resize(cols, rows, true, &mut live, &mut primary_anchors);
            y_after = live.y;
            let mut alt = GridCursor::default();
            self.alternate.resize(cols, rows, false, &mut alt, &mut []);
            clamp_saved(&mut self.saved_primary, cols, rows);
            clamp_saved(&mut self.saved_alt, cols, rows);
        }
        let cursor_shift = (self.primary.screen_top_line() + y_after as u64) as i64
            - (top_before + y_before as u64) as i64;
        let image_anchors = primary_anchors.split_off(first_image_anchor);
        self.restore_image_anchors(&image_lines, &image_anchors, cursor_shift, reflowed);
        self.prune_images();
        // The alternate screen has no scrollback: images on rows dropped
        // from its top are gone.
        let first = self.alternate.first_line() as i64;
        let cell = self.cell_size();
        self.graphics.prune(Screen::Alternate, first, cell);
        self.cursor.set_grid_cursor(live);
        // Put the anchors back.
        let selection_anchors = if self.alt_active {
            alt_anchors
        } else {
            primary_anchors.split_off(command_anchors)
        };
        self.restore_selection_anchors(&selection_anchors);
        let mut mapped = primary_anchors.into_iter();
        for command in self.command.iter_mut().chain(&mut self.finished) {
            for point in command.points_mut() {
                *point = mapped.next().flatten();
            }
        }
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.margin_left = 0;
        self.margin_right = cols - 1;
        self.tabs.resize(cols);
        self.damage_epoch += 1;
        self.lines_epoch += 1;
    }

    /// Drop the primary screen's scrollback (like `CSI 3 J`). A selection
    /// that was entirely in the scrollback is cleared.
    pub fn clear_scrollback(&mut self) {
        self.begin_update();
        self.clear_scrollback_from_app();
        self.check_selection();
    }

    /// Clear the scrollback and the screen above the cursor line, the
    /// usual cmd+k: the cursor line and everything below it move to the
    /// top of the screen, so the prompt being edited stays. If the shell
    /// marks prompts (OSC 133) and the cursor is in one, the whole prompt
    /// is kept, so multi-line prompts survive.
    ///
    /// On the alternate screen only the primary screen's scrollback is
    /// cleared: the full-screen program owns its screen.
    ///
    /// Kept lines keep their absolute line numbers, so marks and the
    /// selection on them stay valid; a selection that was entirely in
    /// the cleared part is cleared.
    pub fn clear_above_cursor(&mut self) {
        self.begin_update();
        if !self.alt_active {
            let top = self.primary.screen_top_line();
            let cursor_line = top + self.cursor.y as u64;
            let keep_from = self
                .command
                .as_ref()
                .filter(|c| c.output.is_none())
                .and_then(|c| c.prompt)
                .map(|p| p.line)
                .filter(|&line| line >= top && line <= cursor_line)
                .unwrap_or(cursor_line);
            // At most the cursor row, so it fits.
            let n = (keep_from - top) as usize;
            if n > 0 {
                let rows = self.rows();
                // Scrolled into the history (keeping line numbers), which
                // is dropped next.
                self.primary
                    .scroll_up(0, rows - 1, n, &Cell::default(), true);
                self.cursor.y -= n;
                if let Some(saved) = &mut self.saved_primary {
                    saved.cursor.y = saved.cursor.y.saturating_sub(n);
                }
            }
        }
        self.clear_scrollback_from_app();
        self.check_selection();
    }

    /// `CSI 3 J` and friends: drop the primary screen's scrollback.
    pub(crate) fn clear_scrollback_from_app(&mut self) {
        self.multicell_before_clear_history();
        self.primary.clear_history();
        self.prune_images();
        self.damage_epoch += 1;
    }

    // ----- configuration ------------------------------------------------------

    /// The current configuration.
    pub fn config(&self) -> &TermConfig {
        &self.config
    }

    /// Apply a new configuration (live reload). The palette is replaced
    /// (dropping colours set by applications), the scrollback limit,
    /// payload caps and word separators take effect immediately, and the
    /// cursor style changes unless an application has set its own. The
    /// initial modes (`grapheme_clustering`, `alternate_scroll`) apply
    /// from the next reset: applications may have changed them.
    ///
    /// A shorter scrollback drops the oldest lines; a selection that was
    /// entirely in them is cleared.
    pub fn set_config(&mut self, config: TermConfig) {
        self.begin_update();
        let style = self.shown_cursor_style();
        if self.cursor_style == self.config.cursor_style {
            self.cursor_style = config.cursor_style;
        }
        self.cursor_style_maybe_changed(style);
        self.primary.set_max_history(config.scrollback_lines);
        self.graphics.set_limit(config.image_memory_limit);
        self.prune_images();
        self.parser.set_config(parser_config(&config));
        self.palette = config.palette.clone();
        self.config = config;
        self.damage_epoch += 1;
        self.check_selection();
    }

    // ----- state accessors ------------------------------------------------------

    /// The current size.
    pub fn size(&self) -> TermSize {
        self.size
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        usize::from(self.size.cols)
    }

    /// Number of screen rows.
    pub fn rows(&self) -> usize {
        usize::from(self.size.rows)
    }

    /// The active grid (primary or alternate screen).
    pub fn grid(&self) -> &Grid {
        if self.alt_active {
            &self.alternate
        } else {
            &self.primary
        }
    }

    /// The primary screen's grid (with scrollback), even while the
    /// alternate screen is active.
    pub fn primary_grid(&self) -> &Grid {
        &self.primary
    }

    /// `true` while the alternate screen is active.
    pub fn is_alt_screen(&self) -> bool {
        self.alt_active
    }

    /// Cursor position and appearance.
    pub fn cursor(&self) -> CursorState {
        CursorState {
            col: self.cursor.x,
            row: self.cursor.y,
            pending_wrap: self.cursor.pending_wrap,
            visible: self.modes.contains(TermModes::SHOW_CURSOR),
            style: self.shown_cursor_style(),
        }
    }

    /// The cursor style shown: `cursor_style`, blinking while mode 12 is
    /// set.
    fn shown_cursor_style(&self) -> CursorStyle {
        CursorStyle {
            blinking: self.cursor_style.blinking || self.cursor_blink_mode,
            ..self.cursor_style
        }
    }

    /// Queue [`TermEvent::CursorStyleChanged`] if the shown cursor style
    /// is no longer `old`.
    fn cursor_style_maybe_changed(&mut self, old: CursorStyle) {
        let style = self.shown_cursor_style();
        if style != old {
            self.push_event(TermEvent::CursorStyleChanged(style));
        }
    }

    /// Boolean modes.
    pub fn modes(&self) -> TermModes {
        let mut modes = self.modes;
        modes.set(TermModes::ALTERNATE_SCREEN, self.alt_active);
        modes
    }

    /// Keyboard modes, for the key encoder.
    pub fn keyboard_modes(&self) -> KeyboardModes {
        self.keyboard
    }

    /// Mouse modes, for the mouse encoder.
    pub fn mouse_modes(&self) -> MouseModes {
        self.mouse
    }

    /// The window title set by the application; `None` means the
    /// default title.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// The icon name set by the application (OSC 0/1); `None` means the
    /// default. Some desktops show it for minimized windows; meltty only
    /// keeps it for the title stack and the owner's use.
    pub fn icon_name(&self) -> Option<&str> {
        self.icon_name.as_deref()
    }

    /// The progress an application reports (OSC 9;4), if any. A reset
    /// and a new shell prompt (OSC 133 `A`) remove it.
    pub fn progress(&self) -> Option<Progress> {
        self.progress
    }

    /// Whether anything moved the cursor since a program last reported
    /// progress: something was printed after it, such as the shell's
    /// next prompt after a program that reported progress and exited.
    /// `false` without progress.
    pub fn printed_since_progress(&self) -> bool {
        self.progress.is_some() && self.progress_at != Some(self.cursor_point())
    }

    /// Remove the progress indicator, as `OSC 9 ; 4 ; 0` would: for the
    /// owner to call when the program that reported it is gone. Queues a
    /// [`TermEvent::ProgressChanged`] if there was one.
    pub fn clear_progress(&mut self) {
        self.set_progress(None);
    }

    /// The working directory the shell last reported (OSC 7), if any.
    /// It survives a reset: it belongs to the shell, not the screen.
    pub fn working_directory(&self) -> Option<&WorkingDirectory> {
        self.cwd.as_ref()
    }

    /// The effective palette (config colours plus application changes).
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// A counter that changes whenever the terminal content may have
    /// changed. Rows record the value of their last change
    /// ([`Row::generation`](crate::Row::generation)).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// A counter that changes when everything must be redrawn (resize,
    /// screen switch, palette change, reverse video, reset).
    pub fn damage_epoch(&self) -> u64 {
        self.damage_epoch
    }

    /// A counter that changes when the line numbers of [`Point`]s may
    /// stop naming the lines they named: a resize (reflowing the primary
    /// screen renumbers its lines) and a reset (new, empty screens).
    /// Nothing else changes it: output, lines leaving the history,
    /// clearing the scrollback and switching screens keep the numbers of
    /// both screens' lines ([`is_alt_screen`](Terminal::is_alt_screen)
    /// tells which screen [`grid`](Terminal::grid) is). Points kept
    /// across a change need to be found again.
    pub fn lines_epoch(&self) -> u64 {
        self.lines_epoch
    }

    // ----- viewport ---------------------------------------------------------------

    /// Lines the viewport is scrolled up into history (0 = live screen).
    pub fn display_offset(&self) -> usize {
        self.grid().display_offset()
    }

    /// Scroll the viewport. Returns `true` if it moved. The alternate
    /// screen has no history, so this does nothing there.
    pub fn scroll_display(&mut self, scroll: Scroll) -> bool {
        grid_mut!(self).scroll_display(scroll)
    }

    /// Scroll the viewport so that `line` is at its top, as far as the
    /// history allows. Returns `true` if the viewport moved.
    pub fn scroll_to_line(&mut self, line: u64) -> bool {
        let grid = self.grid();
        let target = grid
            .screen_top_line()
            .saturating_sub(line.max(grid.first_line()))
            .min(grid.history_len() as u64);
        let delta = target as isize - grid.display_offset() as isize;
        self.scroll_display(Scroll::Delta(delta))
    }

    /// Make `line` visible, the way a search match is shown: if it is
    /// outside the viewport, scroll so that it is in the middle (as far as
    /// the history allows); otherwise leave the viewport alone. Returns
    /// `true` if the viewport moved.
    pub fn reveal_line(&mut self, line: u64) -> bool {
        let grid = self.grid();
        let top = grid.viewport_top_line();
        let rows = grid.rows() as u64;
        if (top..top + rows).contains(&line) {
            return false;
        }
        self.scroll_to_line(line.saturating_sub(rows / 2))
    }

    // ----- events -------------------------------------------------------------------

    /// Take the pending events.
    pub fn drain_events(&mut self) -> std::vec::Drain<'_, TermEvent> {
        self.events.drain(..)
    }

    /// `true` if events are pending.
    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// Change the window title, notifying the owner if it changed.
    pub(crate) fn set_title(&mut self, title: Option<String>) {
        if title != self.title {
            self.title.clone_from(&title);
            self.push_event(TermEvent::TitleChanged(title));
        }
    }

    /// Queue bytes to write back to the PTY.
    pub(crate) fn reply(&mut self, bytes: impl Into<Vec<u8>>) {
        self.push_event(TermEvent::PtyWrite(bytes.into()));
    }

    /// Queue an event, coalescing it with the previous one of the same
    /// kind if it is a reply or a state change. Replies that would take a
    /// `PtyWrite` past [`MAX_REPLY_BYTES`] are dropped.
    pub(crate) fn push_event(&mut self, event: TermEvent) {
        if let TermEvent::PtyWrite(bytes) = &event
            && bytes.len() > MAX_REPLY_BYTES
        {
            log::warn!("dropping a {} byte terminal reply", bytes.len());
            return;
        }
        if let Some(last) = self.events.last_mut()
            && std::mem::discriminant(last) == std::mem::discriminant(&event)
            && (event.is_state() || matches!(event, TermEvent::PtyWrite(_)))
        {
            match (last, event) {
                (TermEvent::PtyWrite(buf), TermEvent::PtyWrite(more)) => {
                    if buf.len() + more.len() <= MAX_REPLY_BYTES {
                        buf.extend_from_slice(&more);
                    }
                }
                (last, event) => *last = event,
            }
            return;
        }
        if self.events.len() < MAX_EVENTS {
            self.events.push(event);
        } else {
            log::warn!("terminal event queue full, dropping {event:?}");
        }
    }

    // ----- geometry helpers ------------------------------------------------------

    /// One past the last column printing may use at the cursor: the right
    /// margin if the cursor is inside it, else the screen edge.
    pub(crate) fn right_limit(&self) -> usize {
        if self.cursor.x <= self.margin_right {
            self.margin_right + 1
        } else {
            self.cols()
        }
    }

    /// `true` if left/right margins cover the full width.
    pub(crate) fn full_width(&self) -> bool {
        self.margin_left == 0 && self.margin_right + 1 == self.cols()
    }

    /// `true` if column `x` is within the left/right margins.
    pub(crate) fn in_lr_margins(&self, x: usize) -> bool {
        x >= self.margin_left && x <= self.margin_right
    }
}

/// The clock's time in seconds since the Unix epoch, as stamped on rows
/// (0 before 1970, the largest `u32` after 2106).
fn unix_time() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
}

fn parser_config(config: &TermConfig) -> ParserConfig {
    ParserConfig {
        max_osc_len: config.max_osc_bytes,
        max_apc_len: config.max_apc_bytes,
    }
}

impl Default for Terminal {
    /// An 80×24 terminal with the default configuration.
    fn default() -> Terminal {
        Terminal::new(TermSize::new(80, 24), TermConfig::default())
    }
}

impl fmt::Debug for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Terminal")
            .field("size", &self.size)
            .field("cursor", &self.cursor())
            .field("modes", &self.modes())
            .field("alt_screen", &self.alt_active)
            .field("history", &self.primary.history_len())
            .finish_non_exhaustive()
    }
}

impl Perform for Terminal {
    #[inline]
    fn print(&mut self, c: char) {
        self.print_char(c);
    }

    #[inline]
    fn print_str(&mut self, s: &str) {
        self.print_text(s);
    }

    fn execute(&mut self, byte: u8) {
        self.execute_c0(byte);
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        self.esc(intermediates, byte);
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        self.csi(params, intermediates, action);
    }

    fn osc_dispatch(&mut self, payload: &[u8], bell_terminated: bool) {
        self.osc(payload, bell_terminated);
    }

    fn hook(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        self.dcs_hook(params, intermediates, action);
    }

    fn put(&mut self, data: &[u8]) {
        self.dcs_put(data);
    }

    fn unhook(&mut self, aborted: bool) {
        self.dcs_unhook(aborted);
    }

    fn apc_dispatch(&mut self, payload: &[u8]) {
        self.apc(payload);
    }

    fn paused(&self) -> bool {
        self.pending_image.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_over_the_cap_are_dropped() {
        let mut t = Terminal::new(TermSize::new(10, 3), TermConfig::default());
        t.reply(vec![b'x'; MAX_REPLY_BYTES + 1]);
        assert!(!t.has_events(), "a single oversized reply");
        t.reply(vec![b'x'; MAX_REPLY_BYTES - 1]);
        t.reply("ab");
        t.reply("c");
        let events: Vec<TermEvent> = t.drain_events().collect();
        let [TermEvent::PtyWrite(bytes)] = events.as_slice() else {
            panic!("one coalesced reply expected: {events:?}");
        };
        assert_eq!(bytes.len(), MAX_REPLY_BYTES);
        assert_eq!(bytes.last(), Some(&b'c'));
    }
}
