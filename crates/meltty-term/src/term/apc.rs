//! APC string sequences: the kitty graphics protocol (`ESC _ G … ESC \`),
//! and the hooks that keep image placements in step with the text.

use std::time::Instant;

use super::Terminal;
use crate::color::Palette;
use crate::graphics::{
    CellSize, Context, Finished, ImageDraw, ImageJob, ImagePixels, ImageStats, IndexedPalette,
    Screen, ScrollEvent, View,
};
use crate::point::Point;

/// Blank lines at most added to the scrollback to scroll past a tall image
/// (kitty's limit); further scrolling only moves images.
const MAX_BLANK_LINES_PAST_IMAGE: u64 = 10_000;

impl Terminal {
    pub(crate) fn apc(&mut self, payload: &[u8]) {
        match payload.split_first() {
            Some((b'G', data)) if self.graphics.enabled() => self.graphics_command(data),
            _ => log::trace!(
                "unhandled APC {:?}",
                String::from_utf8_lossy(&payload[..payload.len().min(64)])
            ),
        }
    }

    /// The images of the active screen.
    pub(crate) fn graphics_screen(&self) -> Screen {
        if self.alt_active {
            Screen::Alternate
        } else {
            Screen::Primary
        }
    }

    pub(crate) fn cell_size(&self) -> CellSize {
        CellSize::new(self.size.cell_width, self.size.cell_height)
    }

    /// What a kitty graphics command needs to know about the terminal.
    fn graphics_context(&self) -> Context {
        Context {
            screen: self.graphics_screen(),
            cursor_x: self.cursor.x,
            cursor_y: self.cursor.y,
            screen_top: self.grid().screen_top_line() as i64,
            cell: self.cell_size(),
            cursor_move: None,
        }
    }

    /// A kitty graphics command.
    fn graphics_command(&mut self, data: &[u8]) {
        let mut ctx = self.graphics_context();
        let answer = self.graphics.command(data, &mut ctx);
        self.graphics_answer(answer, &ctx);
    }

    /// Send a kitty graphics command's answer, and move the cursor past
    /// the image it placed.
    fn graphics_answer(&mut self, answer: Option<Vec<u8>>, ctx: &Context) {
        if let Some(answer) = answer {
            self.reply(answer);
        }
        if let Some((cols, rows)) = ctx.cursor_move {
            self.move_past_image(cols, rows);
        }
    }

    /// Store, place and answer for a decoded image.
    pub(crate) fn finish_image_job(&mut self, job: ImageJob) {
        if !self.graphics.enabled() {
            // Turned off while the image was decoded.
            return;
        }
        let mut ctx = self.graphics_context();
        match job.finish(&mut self.graphics, &mut ctx) {
            Finished::Answer(answer) => self.graphics_answer(answer, &ctx),
            Finished::Inline(args, image) => self.place_iterm(&args, image),
            Finished::Nothing => {}
        }
    }

    /// Move the cursor after placing an image: right by `cols`, down by
    /// `rows`, to the next line if past the right edge, scrolling if past
    /// the bottom margin (like kitty).
    fn move_past_image(&mut self, cols: u32, rows: u32) {
        let (top, bottom) = (self.scroll_top as u64, self.scroll_bottom as u64);
        let mut x = self.cursor.x as u64 + u64::from(cols);
        let mut y = self.cursor.y as u64 + u64::from(rows);
        let in_margins = (top..=bottom).contains(&y);
        if x >= self.cols() as u64 {
            x = 0;
            y += 1;
        }
        if y > bottom {
            self.scroll_past_image(y - bottom);
        }
        let (min_y, max_y) = if in_margins {
            (top, bottom)
        } else {
            (0, self.rows() as u64 - 1)
        };
        self.cursor.x = x.min(self.cols() as u64 - 1) as usize;
        self.cursor.y = y.clamp(min_y, max_y) as usize;
        self.cursor.pending_wrap = false;
    }

    /// Scroll up by `count` lines after placing an image taller than the
    /// space below the cursor. Unlike SU this goes on after the region is
    /// blank, so the image (and the text above it) moves by the full
    /// amount, with a bounded number of blank scrollback lines.
    pub(crate) fn scroll_past_image(&mut self, mut count: u64) {
        let region = (self.scroll_bottom + 1 - self.scroll_top) as u64;
        let mut text = count.min(self.rows() as u64);
        let history = !self.alt_active && self.scroll_top == 0 && self.full_width();
        if history {
            let max = (self.primary.max_history() as u64).min(MAX_BLANK_LINES_PAST_IMAGE);
            text += (count - text).min(max);
        }
        count -= text;
        while text > 0 {
            let n = text.min(region);
            self.scroll_region_up(n as usize);
            text -= n;
        }
        if count > 0 && self.full_width() {
            let amount = count.min(i32::MAX as u64 / 2) as i64;
            let top = self.grid().screen_top_line();
            self.scroll_images(-amount, top, history);
        }
    }

    /// Move the active screen's placements after its scroll region
    /// scrolled by `amount` lines (negative: up); `before` is the absolute
    /// line of the top screen row before the scroll.
    pub(crate) fn scroll_images(&mut self, amount: i64, before: u64, history: bool) {
        let screen = self.graphics_screen();
        if !self.graphics.has_placements(screen) {
            return;
        }
        let cell = self.cell_size();
        let grid = self.grid();
        let ev = ScrollEvent {
            amount,
            top: self.scroll_top as i64,
            bottom: self.scroll_bottom as i64,
            has_margins: self.scroll_top != 0 || self.scroll_bottom + 1 != self.rows(),
            history,
            screen_top_before: before as i64,
            screen_top_after: grid.screen_top_line() as i64,
            no_scrollback: self.alt_active,
        };
        let first = grid.first_line() as i64;
        self.graphics.scroll(screen, &ev, cell);
        if history {
            self.graphics.prune(screen, first, cell);
        }
    }

    /// The lines of the primary screen's placements (in the order of
    /// [`Graphics::anchors`](crate::graphics::Graphics::anchors)), and
    /// the start of each line as a resize anchor.
    pub(crate) fn image_anchors(&self) -> (Vec<u64>, Vec<Option<Point>>) {
        let lines = self.graphics.anchors(Screen::Primary);
        let anchors = lines
            .iter()
            .map(|&line| (i64::try_from(line).is_ok()).then_some(Point::new(line, 0)))
            .collect();
        (lines, anchors)
    }

    /// Move the primary screen's placements to where a resize took their
    /// [`image_anchors`](Terminal::image_anchors). A line the resize could
    /// not follow (blank rows below the cursor, which a reflow drops, or
    /// lines no longer stored) moves with the cursor line by
    /// `cursor_shift`, as kitty moves every image; after a reflow it stays
    /// on the screen.
    pub(crate) fn restore_image_anchors(
        &mut self,
        lines: &[u64],
        anchors: &[Option<Point>],
        cursor_shift: i64,
        reflowed: bool,
    ) {
        let last = self.primary.end_line().saturating_sub(1);
        let moved: Vec<u64> = lines
            .iter()
            .zip(anchors)
            .map(|(&line, anchor)| match anchor {
                Some(p) => p.line,
                // Above line 0: not a line the grid stores.
                None if i64::try_from(line).is_err() => line,
                None => {
                    let line = line.saturating_add_signed(cursor_shift);
                    if reflowed { line.min(last) } else { line }
                }
            })
            .collect();
        self.graphics.set_anchors(Screen::Primary, &moved);
    }

    /// Drop the primary screen's placements on lines that left the
    /// scrollback.
    pub(crate) fn prune_images(&mut self) {
        let cell = self.cell_size();
        let first = self.primary.first_line() as i64;
        self.graphics.prune(Screen::Primary, first, cell);
    }

    /// Clear the active screen's placements (ED 2: those not in the
    /// scrollback; ED 3 and entering the alternate screen: all).
    pub(crate) fn clear_images(&mut self, screen: Screen, all: bool) {
        let cell = self.cell_size();
        let top = match screen {
            Screen::Primary => self.primary.screen_top_line(),
            Screen::Alternate => self.alternate.screen_top_line(),
        };
        self.graphics.clear(screen, all, top as i64, cell);
    }

    // ----- drawing ------------------------------------------------------------------------

    /// The image placements visible in the viewport of the active screen,
    /// and the images its Unicode placeholder cells
    /// ([`PLACEHOLDER`](crate::graphics::PLACEHOLDER)) show, in drawing
    /// order, into `out` (cleared first). Positions are in pixels relative
    /// to the top-left corner of the cell grid, using the cell size of the
    /// last [`resize`](Terminal::resize).
    ///
    /// Returns when the next animation frame is due, if any image is
    /// animating (call again then).
    pub fn image_draws(&mut self, now: Instant, out: &mut Vec<ImageDraw>) -> Option<Instant> {
        let view = View {
            screen: self.graphics_screen(),
            top: self.grid().viewport_top_line() as i64,
            rows: self.rows(),
            cell: self.cell_size(),
        };
        let grid = if self.alt_active {
            &self.alternate
        } else {
            &self.primary
        };
        let rows = grid.viewport().map(|(_, row)| row);
        self.graphics.draws(view, rows, now, out)
    }

    /// The current pixels of image `key` (from an [`ImageDraw`]). Indexed
    /// colour images are drawn with the terminal's current colours.
    pub fn image_pixels(&mut self, key: u64) -> Option<ImagePixels> {
        let palette = &self.palette;
        self.graphics.pixels(key, || indexed_palette(palette))
    }

    /// Whether image `key` still exists (for dropping cached textures).
    pub fn has_image(&self, key: u64) -> bool {
        self.graphics.has_image(key)
    }

    /// How many images the terminal stores, and their memory.
    pub fn image_stats(&self) -> ImageStats {
        self.graphics.stats()
    }
}

/// The colours of indexed colour images (`f=8`, `f=16`) and a fingerprint
/// of them. Indices 0–247 are the 256-colour palette; 248 is the default
/// background, 249 the default foreground, 250/251 the selection colours
/// (the default foreground/background here, as selections take the cell
/// colours), 252/253 the cursor colours, 254 the URL colour and 255 the
/// foreground.
fn indexed_palette(palette: &Palette) -> (u64, IndexedPalette) {
    let mut colors = [[0u8; 3]; 256];
    let rgb = |c: crate::Rgb| [c.r, c.g, c.b];
    for (slot, c) in colors.iter_mut().zip(palette.colors.iter()) {
        *slot = rgb(*c);
    }
    let fg = rgb(palette.foreground);
    let bg = rgb(palette.background);
    colors[248] = bg;
    colors[249] = fg;
    colors[250] = fg;
    colors[251] = bg;
    colors[252] = palette.cursor.map_or(fg, rgb);
    colors[253] = palette.cursor_text.map_or(bg, rgb);
    colors[254] = fg;
    colors[255] = fg;
    // FNV-1a.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for b in colors.iter().flatten() {
        hash = (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    (hash, colors)
}
