//! Inline images placed at the cursor: sixel (`DCS P1 ; P2 ; P3 q … ST`)
//! and iTerm2's files (`OSC 1337 ; File = args : base64 ST`, or in parts
//! with `MultipartFile`, `FilePart` and `FileEnd`).
//!
//! The decoders live in [`crate::graphics`]; this module hands them the
//! data, places the finished image at the cursor and moves the cursor
//! past it: like xterm for sixel, like iTerm2 for its files (the image
//! takes over the cells it covers, and the cursor ends right of its last
//! row).
//!
//! Sixel modes:
//!
//! - DECSDM (mode 80, sixel display mode): images go to the top-left
//!   corner of the screen, cropped to it, and the cursor stays put.
//! - Mode 1070 (private colour registers, set by default): every image
//!   starts with the default palette; reset, images share one palette.
//! - Mode 8452: the cursor ends right of the image instead of at its
//!   left edge.
//!
//! XTSMGRAPHICS (`CSI ? Pi ; Pa ; Pv S`) reads and sets the number of
//! colour registers and reads the sixel geometry.

use meltty_vt::Params;

use super::{TermModes, Terminal, grid_mut};
use crate::graphics::iterm::{self, Args};
use crate::graphics::sixel;
use crate::graphics::{Frame, InlineImage, InlinePlace};

impl Terminal {
    // ----- sixel ------------------------------------------------------------------------

    /// `DCS P1 ; P2 ; P3 q`: a sixel image starts. `P2` is the background
    /// mode; the aspect ratio `P1` and grid size `P3` are ignored (pixels
    /// are square, like xterm).
    pub(crate) fn sixel_hook(&mut self, params: &Params) {
        self.graphics.sixel_start(params.value_or(1, 0));
    }

    /// Sixel data.
    pub(crate) fn sixel_put(&mut self, data: &[u8]) {
        self.graphics.sixel_feed(data);
    }

    /// The sixel DCS ended. An aborted image is shown as far as it got
    /// (terminals draw sixels as they arrive).
    pub(crate) fn sixel_unhook(&mut self) {
        if let Some(image) = self.graphics.sixel_finish() {
            self.place_sixel(image);
        }
    }

    /// Set a sixel mode (80, 1070 or 8452).
    pub(crate) fn set_sixel_mode(&mut self, mode: u16, on: bool) {
        let settings = self.graphics.sixel_settings_mut();
        match mode {
            80 => settings.display_mode = on,
            1070 => settings.private_registers = on,
            8452 => settings.cursor_right = on,
            _ => {}
        }
    }

    /// Whether a sixel mode (80, 1070 or 8452) is set.
    pub(crate) fn sixel_mode(&self, mode: u16) -> bool {
        let settings = self.graphics.sixel_settings();
        match mode {
            80 => settings.display_mode,
            1070 => settings.private_registers,
            8452 => settings.cursor_right,
            _ => false,
        }
    }

    /// XTSMGRAPHICS (`CSI ? Pi ; Pa ; Pv S`), like xterm: item `Pi` 1 is
    /// the number of colour registers, 2 the sixel geometry in pixels (3,
    /// ReGIS, is not supported); action `Pa` 1 reads, 2 resets, 3 sets to
    /// `Pv` and 4 reads the maximum. The geometry cannot be changed. The
    /// reply is `CSI ? Pi ; Ps ; value S` with status `Ps` 0 on success,
    /// 1 for a bad item, 2 for a bad action and 3 for a failure.
    pub(crate) fn graphics_attributes(&mut self, params: &Params) {
        if params.len() < 2 {
            return;
        }
        let item = params.value_or(0, 0);
        let action = params.value_or(1, 0);
        let cell = self.cell_size();
        let settings = self.graphics.sixel_settings_mut();
        let result: Result<(u32, Option<u32>), u8> = match (item, action) {
            (1, 1) => Ok((settings.registers as u32, None)),
            (1, 2) => {
                settings.registers = sixel::MAX_REGISTERS;
                Ok((settings.registers as u32, None))
            }
            (1, 3) => match params.value(2).map(usize::from) {
                Some(n @ 2..=sixel::MAX_REGISTERS) => {
                    settings.registers = n;
                    Ok((n as u32, None))
                }
                _ => Err(3),
            },
            (1, 4) => Ok((sixel::MAX_REGISTERS as u32, None)),
            (2, 1) => {
                let width = (self.cols() as u32).saturating_mul(cell.w);
                let height = (self.rows() as u32).saturating_mul(cell.h);
                Ok((
                    width.min(sixel::MAX_SIZE),
                    Some(height.min(sixel::MAX_SIZE)),
                ))
            }
            (2, 2 | 3) => Err(3),
            (2, 4) => Ok((sixel::MAX_SIZE, Some(sixel::MAX_SIZE))),
            (1 | 2, _) => Err(2),
            _ => Err(1),
        };
        let reply = match result {
            Ok((value, None)) => format!("\x1b[?{item};0;{value}S"),
            Ok((width, Some(height))) => format!("\x1b[?{item};0;{width};{height}S"),
            Err(status) => format!("\x1b[?{item};{status}S"),
        };
        self.reply(reply);
    }

    fn place_sixel(&mut self, mut image: sixel::Image) {
        let cell = self.cell_size();
        let settings = self.graphics.sixel_settings();
        let (display_mode, cursor_right) = (settings.display_mode, settings.cursor_right);
        let top = self.grid().screen_top_line() as i64;
        if display_mode {
            // At the top-left corner, without scrolling: what does not
            // fit on the screen is lost.
            let width = (self.cols() as u32).saturating_mul(cell.w);
            let height = (self.rows() as u32).saturating_mul(cell.h);
            crop(&mut image, width, height);
            self.add_sixel(image, top, 0);
            return;
        }
        let rows = image.height.div_ceil(cell.h) as usize;
        let cols = image.width.div_ceil(cell.w) as usize;
        let (x0, y0) = (self.cursor.x, self.cursor.y);
        self.add_sixel(image, top + y0 as i64, x0 as i64);

        // Like xterm: the cursor ends on the image's last row, at its left
        // edge (or right of it with mode 8452), scrolling if the image
        // reaches below the bottom margin.
        let in_region = y0 <= self.scroll_bottom;
        let bottom = if in_region {
            self.scroll_bottom
        } else {
            self.rows() - 1
        };
        let mut y = y0.saturating_add(rows - 1);
        if y > bottom {
            if in_region {
                self.scroll_past_image((y - bottom) as u64);
            }
            y = bottom;
        }
        let mut x = x0;
        if cursor_right {
            x = x0.saturating_add(cols);
            if x > self.margin_right {
                x = self.margin_left;
                if y == bottom && in_region {
                    self.scroll_past_image(1);
                } else {
                    y = (y + 1).min(self.rows() - 1);
                }
            }
        }
        self.cursor.x = x.min(self.cols() - 1);
        self.cursor.y = y;
        self.cursor.pending_wrap = false;
    }

    // ----- iTerm2 files -----------------------------------------------------------------

    /// `File=args:base64`: a whole file in one sequence.
    pub(crate) fn iterm_file(&mut self, args_and_data: &[u8]) {
        if let Some((args, image)) = self.graphics.iterm_file(args_and_data) {
            self.place_iterm(&args, image);
        }
    }

    /// `MultipartFile=args`: a multipart transfer starts.
    pub(crate) fn iterm_multipart_start(&mut self, args: &[u8]) {
        self.graphics.iterm_upload_start(args);
    }

    /// `FilePart=base64`: one part of a multipart transfer.
    pub(crate) fn iterm_file_part(&mut self, data: &[u8]) {
        self.graphics.iterm_upload_part(data);
    }

    /// `FileEnd`: the multipart transfer is complete.
    pub(crate) fn iterm_file_end(&mut self) {
        if let Some((args, image)) = self.graphics.iterm_upload_end() {
            self.place_iterm(&args, image);
        }
    }

    /// Show an iTerm2 image at the cursor, sized by `args`. Like iTerm2,
    /// the image takes over (blanks) the cells it covers, a line feed
    /// moves between its rows (scrolling at the bottom margin), and the
    /// cursor ends on its last row, right of it: at the right edge, with
    /// a pending wrap. WezTerm's `doNotMoveCursor` leaves the cursor (and
    /// the screen) where it was.
    fn place_iterm(&mut self, args: &Args, image: InlineImage) {
        let cell = self.cell_size();
        let screen = self.graphics_screen();
        let (x0, y0) = (self.cursor.x, self.cursor.y);
        let layout = iterm::layout(
            args,
            image.width,
            image.height,
            cell,
            self.cols() as u32,
            self.rows() as u32,
            x0 as u32,
        );
        let place = InlinePlace {
            line: self.grid().screen_top_line() as i64 + y0 as i64,
            col: x0 as i64,
            cols: layout.cols,
            rows: layout.rows,
            extent: Some(layout.extent),
            owns_cells: true,
        };
        if self
            .graphics
            .add_inline(screen, image, place, cell)
            .is_none()
        {
            return;
        }
        let blank = self.cursor.pen.blank();
        let (cols, rows) = (layout.cols as usize, layout.rows as usize);
        let x_end = x0.saturating_add(cols).min(self.cols());
        if !args.move_cursor {
            for y in y0..y0.saturating_add(rows).min(self.rows()) {
                grid_mut!(self).row_mut(y).erase(x0..x_end, &blank);
            }
            return;
        }
        for row in 0..rows {
            if row > 0 {
                self.index();
            }
            let y = self.cursor.y;
            grid_mut!(self).row_mut(y).erase(x0..x_end, &blank);
        }
        let x = x0.saturating_add(cols);
        if x >= self.cols() {
            self.cursor.x = self.cols() - 1;
            self.cursor.pending_wrap = self.modes.contains(TermModes::AUTOWRAP);
        } else {
            self.cursor.x = x;
            self.cursor.pending_wrap = false;
        }
    }

    /// Store a sixel image at `line`, `col` (at its own pixel size).
    fn add_sixel(&mut self, image: sixel::Image, line: i64, col: i64) {
        let cell = self.cell_size();
        let screen = self.graphics_screen();
        let inline = InlineImage {
            width: image.width,
            height: image.height,
            frames: vec![Frame::new(image.rgba)],
            loops: 0,
            opaque: image.opaque,
        };
        let place = InlinePlace {
            line,
            col,
            cols: 0,
            rows: 0,
            extent: None,
            owns_cells: false,
        };
        self.graphics.add_inline(screen, inline, place, cell);
    }
}

/// Cut `image` down to at most `width × height` pixels.
fn crop(image: &mut sixel::Image, width: u32, height: u32) {
    let (w, h) = (image.width.min(width), image.height.min(height));
    if (w, h) == (image.width, image.height) {
        return;
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for row in image
        .rgba
        .chunks_exact(image.width as usize * 4)
        .take(h as usize)
    {
        rgba.extend_from_slice(&row[..w as usize * 4]);
    }
    image.width = w;
    image.height = h;
    image.rgba = rgba;
}
