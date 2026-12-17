//! Sixel graphics (`DCS P1 ; P2 ; P3 q data ST`), decoded as the data
//! streams in.
//!
//! The DCS is never buffered: each chunk handed to [`Decoder::feed`] is
//! drawn straight into an RGBA canvas that grows as sixels land on it,
//! bounded by [`MAX_SIZE`] pixels per side, a byte budget and a budget of
//! pixel writes. Pixels beyond those limits are dropped, never an error.
//!
//! The work an image costs (pixels allocated and written) is paid for by
//! its data: each byte earns [`CREDIT_PER_BYTE`] pixels of work, on top
//! of a reserve of [`MAX_CREDIT`] that refills as data comes. A few
//! bytes of raster attributes or repeats cannot make the terminal fill
//! hundreds of megabytes over and over.
//!
//! Supported: sixels (`?`…`~`), repeats (`!n`), colour introducers
//! (`#n` selects a register, `#n;1;h;l;s` defines it in HLS, `#n;2;r;g;b`
//! in RGB percentages), raster attributes (`"pan;pad;ph;pv`), graphics
//! carriage return (`$`) and new line (`-`). The background mode `P2`
//! decides whether pixels no sixel sets get colour register 0 (0 or 2,
//! like the VT340 and xterm) or stay transparent (1). Pixels are square:
//! `P1`'s aspect ratios are ignored like xterm does, and raster
//! attributes can only ask for pixels an integer number of times taller
//! than wide.
//!
//! Colour registers: 1024, the first 16 set to the VT340's default
//! colours. Each image starts with that palette (xterm's private colour
//! registers, mode 1070) or shares one palette with every other image of
//! the terminal when the mode is reset.
//!
//! See <https://vt100.net/docs/vt3xx-gp/chapter14.html>.

use std::fmt;

use super::MAX_DIMENSION;

/// Colour registers an image can use.
pub const MAX_REGISTERS: usize = 1024;

/// Largest width or height of a sixel image, in pixels.
pub const MAX_SIZE: u32 = MAX_DIMENSION;

/// Most a raster attribute can stretch pixels vertically.
const MAX_ASPECT: u32 = 10;

/// Most pixel writes one image may cost, whatever its size.
const MAX_WORK: u64 = 1 << 28;

/// Pixel writes an image may cost besides [`OVERDRAW`] per pixel of its
/// canvas.
const MIN_WORK: u64 = 1 << 20;

/// Times an image may write each pixel of its canvas on average. Real
/// images write each pixel about once; repeats drawn over the same band
/// again and again (a few bytes each) are dropped past this, so the
/// work an image costs follows its size rather than its data.
const OVERDRAW: u64 = 4;

/// Pixels of work (allocated or written) each byte of sixel data pays
/// for. Real images cost a few pixels per byte; a flat colour drawn with
/// repeats costs up to about a thousand.
pub(crate) const CREDIT_PER_BYTE: u64 = 1024;

/// Most work credit kept in reserve: enough for a large image drawn in
/// a few bytes now and then, not for a stream of them.
pub(crate) const MAX_CREDIT: u64 = 1 << 27;

/// Colour register used until the image selects one (xterm's choice).
const DEFAULT_REGISTER: usize = 3;

/// The VT340's default colour registers 0–15, in percent.
const VT340_COLORS: [[u8; 3]; 16] = [
    [0, 0, 0],
    [20, 20, 80],
    [80, 13, 13],
    [20, 80, 20],
    [80, 20, 80],
    [20, 80, 80],
    [80, 80, 20],
    [53, 53, 53],
    [26, 26, 26],
    [33, 33, 60],
    [60, 26, 26],
    [33, 60, 33],
    [60, 33, 60],
    [33, 60, 60],
    [60, 60, 33],
    [80, 80, 80],
];

/// A colour component in percent (clamped to 100) as a byte.
fn percent(p: u32) -> u8 {
    ((p.min(100) * 255 + 50) / 100) as u8
}

/// DEC's HLS (hue 0 = blue, 120 = red, 240 = green; lightness and
/// saturation in percent) as RGB.
pub(crate) fn hls_to_rgb(h: u32, l: u32, s: u32) -> [u8; 3] {
    let l = f64::from(l.min(100)) / 100.0;
    let s = f64::from(s.min(100)) / 100.0;
    // DEC hues are the usual ones turned by 120°: blue is at 0.
    let h = f64::from((h % 360 + 240) % 360) / 60.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let byte = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [byte(r), byte(g), byte(b)]
}

/// The colour registers.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Palette(Box<[[u8; 3]; MAX_REGISTERS]>);

impl Default for Palette {
    /// The VT340's 16 default colours, black for the other registers.
    fn default() -> Palette {
        let mut colors = Box::new([[0u8; 3]; MAX_REGISTERS]);
        for (slot, c) in colors.iter_mut().zip(VT340_COLORS) {
            *slot = c.map(|p| percent(u32::from(p)));
        }
        Palette(colors)
    }
}

impl fmt::Debug for Palette {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Palette").field(&&self.0[..16]).finish()
    }
}

/// A terminal's sixel settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    /// Sixel display mode (DECSDM, mode 80): images go to the top-left
    /// corner of the screen without scrolling or moving the cursor.
    pub display_mode: bool,
    /// Private colour registers (mode 1070): every image starts with the
    /// default palette instead of the shared one.
    pub private_registers: bool,
    /// Mode 8452: the cursor ends right of an image instead of below its
    /// left edge.
    pub cursor_right: bool,
    /// Colour registers images may use (XTSMGRAPHICS), 1 to
    /// [`MAX_REGISTERS`]; register numbers wrap around.
    pub registers: usize,
    /// The palette images share while private registers are off.
    pub shared: Palette,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            display_mode: false,
            private_registers: true,
            cursor_right: false,
            registers: MAX_REGISTERS,
            shared: Palette::default(),
        }
    }
}

/// A decoded sixel image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Image {
    pub width: u32,
    pub height: u32,
    /// Straight RGBA, `width × height × 4` bytes.
    pub rgba: Vec<u8>,
    /// No pixel is transparent.
    pub opaque: bool,
}

/// What the parser is in the middle of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Sixels and the start of commands.
    Ground,
    /// `!`: the repeat count.
    Repeat,
    /// `#`: colour parameters.
    Color,
    /// `"`: raster attribute parameters.
    Raster,
}

/// Most numeric parameters a command keeps (the colour introducer has 5).
const MAX_PARAMS: usize = 5;

/// Asked before the canvas allocation grows, with the bytes it holds and
/// how many more it needs: whether it may take them (the memory quota
/// makes room for them first).
pub(crate) type Room<'a> = dyn FnMut(usize, usize) -> bool + 'a;

/// The pixels drawn so far. Alpha 0 marks pixels no sixel has set.
#[derive(Debug, Clone, Default)]
struct Canvas {
    /// RGBA, `stride × rows` pixels.
    pixels: Vec<u8>,
    /// Allocated width and height in pixels.
    stride: u32,
    rows: u32,
    /// Extent of the pixels set.
    width: u32,
    height: u32,
    /// Largest allocation allowed, in bytes.
    max_bytes: usize,
    /// Pixels of work the data has paid for and the canvas may still
    /// spend.
    credit: u64,
}

/// Pixels in a `w × h` area.
fn area(w: u32, h: u32) -> u64 {
    u64::from(w) * u64::from(h)
}

impl Canvas {
    fn fits(&self, w: u32, h: u32) -> bool {
        (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .is_some_and(|n| n <= self.max_bytes)
    }

    /// Pixels of work making the image `w × h` costs: none if it is
    /// allocated, else a new allocation and a copy of the pixels.
    fn growth(&self, w: u32, h: u32) -> u64 {
        if w <= self.stride && h <= self.rows {
            0
        } else {
            area(w, h)
        }
    }

    /// Whether the allocation may become `w × h` pixels: within the
    /// budget and the credit, and `room` grants what it needs more.
    fn may_take(&self, w: u32, h: u32, room: &mut Room<'_>) -> bool {
        let held = self.pixels.capacity();
        self.fits(w, h) && self.growth(w, h) <= self.credit && {
            let bytes = w as usize * h as usize * 4;
            bytes <= held || room(held, bytes - held)
        }
    }

    /// Make room for `w × h` pixels (both at most [`MAX_SIZE`]), growing
    /// geometrically when the budget and `room` allow. `false` if it does
    /// not fit.
    fn reserve(&mut self, w: u32, h: u32, exact: bool, room: &mut Room<'_>) -> bool {
        if w <= self.stride && h <= self.rows {
            return true;
        }
        let grow = |have: u32, want: u32, min: u32| {
            if want <= have {
                have
            } else if exact {
                want
            } else {
                want.max(have.saturating_mul(2)).max(min).min(MAX_SIZE)
            }
        };
        let (mut sw, mut sh) = (grow(self.stride, w, 64), grow(self.rows, h, 36));
        if !self.may_take(sw, sh, room) {
            (sw, sh) = (w.max(self.stride), h.max(self.rows));
            if !self.may_take(sw, sh, room) {
                return false;
            }
        }
        self.credit -= self.growth(sw, sh);
        if sw == self.stride {
            let bytes = sw as usize * sh as usize * 4;
            self.pixels.reserve_exact(bytes - self.pixels.len());
            self.pixels.resize(bytes, 0);
        } else {
            let mut pixels = vec![0u8; sw as usize * sh as usize * 4];
            let old = self.stride as usize * 4;
            if old > 0 {
                for (src, dst) in self
                    .pixels
                    .chunks_exact(old)
                    .zip(pixels.chunks_exact_mut(sw as usize * 4))
                {
                    dst[..old].copy_from_slice(src);
                }
            }
            self.pixels = pixels;
        }
        self.stride = sw;
        self.rows = sh;
        true
    }

    /// Take the pixels as a `w × h` image, pixels outside the allocation
    /// unset. The allocation is reused when it is at least `w` wide (rows
    /// then only move towards its start), so finishing an image does not
    /// need memory for a second copy of it.
    fn take(&mut self, w: u32, h: u32) -> Vec<u8> {
        let stride = self.stride as usize * 4;
        let (row, h) = (w as usize * 4, h as usize);
        let rows = (self.rows as usize).min(h);
        let mut pixels = std::mem::take(&mut self.pixels);
        if stride == 0 {
            return vec![0; h * row];
        }
        if row > stride {
            // Declared wider than anything drawn (raster attributes after
            // the first sixel): the rows spread out.
            let mut out = vec![0; h * row];
            for (src, dst) in pixels.chunks_exact(stride).zip(out.chunks_exact_mut(row)) {
                dst[..stride].copy_from_slice(src);
            }
            return out;
        }
        if row < stride {
            for y in 1..rows {
                pixels.copy_within(y * stride..y * stride + row, y * row);
            }
        }
        pixels.truncate(rows * row);
        pixels.resize(h * row, 0);
        // A few rows to spare (the last band of a declared size) are not
        // worth a copy of the whole image.
        if pixels.capacity() - pixels.len() > pixels.len() / 8 {
            pixels.shrink_to_fit();
        }
        pixels
    }

    /// Most pixel writes an image on this canvas may cost (the credit
    /// aside).
    fn work_budget(&self) -> u64 {
        let pixels = u64::from(self.stride) * u64::from(self.rows);
        MIN_WORK
            .saturating_add(OVERDRAW.saturating_mul(pixels))
            .min(MAX_WORK)
    }

    /// Set pixels `x0..x1` of row `y` (inside the allocation) to `color`.
    #[inline]
    fn fill(&mut self, y: u32, x0: u32, x1: u32, color: [u8; 4]) {
        let start = (y as usize * self.stride as usize + x0 as usize) * 4;
        let end = start + (x1 - x0) as usize * 4;
        self.pixels[start..end].as_chunks_mut::<4>().0.fill(color);
    }
}

/// A sixel image being received.
#[derive(Debug, Clone)]
pub(crate) struct Decoder {
    state: State,
    params: [u32; MAX_PARAMS],
    /// Parameters started (digits or `;` seen), at most [`MAX_PARAMS`].
    nparams: usize,
    /// Repeat count being read.
    count: u32,
    /// Column of the next sixel.
    x: u32,
    /// Top pixel row of the current band of sixels.
    band: u32,
    /// Pixel rows per sixel row.
    aspect: u32,
    register: usize,
    color: [u8; 4],
    palette: Palette,
    registers: usize,
    /// Background mode 1: pixels not set stay transparent.
    transparent: bool,
    /// A sixel was drawn: the aspect ratio is fixed.
    started: bool,
    /// Size given by the raster attributes, in pixels.
    declared: (u32, u32),
    /// Pixel writes so far.
    work: u64,
    canvas: Canvas,
}

impl Decoder {
    /// A decoder for an image with background mode `p2`, using the
    /// palette `settings` give it. Its pixels may take up to `max_bytes`.
    pub fn new(p2: u16, settings: &Settings, max_bytes: usize) -> Decoder {
        let palette = if settings.private_registers {
            Palette::default()
        } else {
            settings.shared.clone()
        };
        let registers = settings.registers.clamp(1, MAX_REGISTERS);
        let register = DEFAULT_REGISTER % registers;
        let [r, g, b] = palette.0[register];
        Decoder {
            state: State::Ground,
            params: [0; MAX_PARAMS],
            nparams: 0,
            count: 0,
            x: 0,
            band: 0,
            aspect: 1,
            register,
            color: [r, g, b, 0xff],
            palette,
            registers,
            transparent: p2 == 1,
            started: false,
            declared: (0, 0),
            work: 0,
            canvas: Canvas {
                max_bytes,
                credit: MAX_CREDIT,
                ..Canvas::default()
            },
        }
    }

    /// The decoder with `credit` pixels of work paid for in advance
    /// (what earlier images left), instead of a full reserve.
    pub fn with_credit(mut self, credit: u64) -> Decoder {
        self.canvas.credit = credit.min(MAX_CREDIT);
        self
    }

    /// Credit left for the next image.
    pub fn credit(&self) -> u64 {
        self.canvas.credit
    }

    /// Memory the image holds so far.
    pub fn held(&self) -> usize {
        self.canvas.pixels.capacity()
    }

    /// Decode a chunk of the DCS data. The canvas grows only as far as
    /// `room` allows; pixels past that are dropped.
    pub fn feed(&mut self, data: &[u8], room: &mut Room<'_>) {
        let earned = CREDIT_PER_BYTE.saturating_mul(data.len() as u64);
        self.canvas.credit = self.canvas.credit.saturating_add(earned).min(MAX_CREDIT);
        for &b in data {
            self.byte(b, room);
        }
    }

    fn byte(&mut self, b: u8, room: &mut Room<'_>) {
        match self.state {
            State::Ground => self.ground(b, room),
            State::Repeat => match b {
                b'0'..=b'9' => {
                    self.count = self
                        .count
                        .saturating_mul(10)
                        .saturating_add(u32::from(b - b'0'));
                }
                b'?'..=b'~' => {
                    self.state = State::Ground;
                    self.sixel(b - b'?', self.count.max(1), room);
                }
                // Controls and spaces are ignored anywhere.
                0..=b' ' => {}
                _ => {
                    // A repeat must be followed by a sixel: drop it.
                    self.state = State::Ground;
                    self.ground(b, room);
                }
            },
            State::Color | State::Raster => match b {
                b'0'..=b'9' => {
                    if self.nparams == 0 {
                        self.nparams = 1;
                    }
                    if let Some(p) = self.params.get_mut(self.nparams - 1) {
                        *p = p.saturating_mul(10).saturating_add(u32::from(b - b'0'));
                    }
                }
                b';' => {
                    // `;` ends a parameter (an empty one is 0).
                    self.nparams = (self.nparams.max(1) + 1).min(MAX_PARAMS + 1);
                }
                0..=b' ' => {}
                _ => {
                    if self.state == State::Color {
                        self.color_command();
                    } else {
                        self.raster_command(room);
                    }
                    self.state = State::Ground;
                    self.ground(b, room);
                }
            },
        }
    }

    fn ground(&mut self, b: u8, room: &mut Room<'_>) {
        match b {
            b'?'..=b'~' => self.sixel(b - b'?', 1, room),
            b'!' => {
                self.state = State::Repeat;
                self.count = 0;
            }
            b'#' | b'"' => {
                self.state = if b == b'#' {
                    State::Color
                } else {
                    State::Raster
                };
                self.params = [0; MAX_PARAMS];
                self.nparams = 0;
            }
            b'$' => self.x = 0,
            b'-' => {
                self.x = 0;
                self.band = self.band.saturating_add(6 * self.aspect).min(MAX_SIZE);
            }
            // Spaces, controls and unknown characters are ignored.
            _ => {}
        }
    }

    /// The parameter `i` (0 if not given).
    fn param(&self, i: usize) -> u32 {
        if i < self.nparams { self.params[i] } else { 0 }
    }

    /// `#Pc` selects register `Pc`; `#Pc;Pu;Px;Py;Pz` also defines it.
    fn color_command(&mut self) {
        if self.nparams == 0 {
            return;
        }
        let register = self.param(0) as usize % self.registers;
        if self.nparams >= 5 {
            let (x, y, z) = (self.param(2), self.param(3), self.param(4));
            let rgb = match self.param(1) {
                1 => Some(hls_to_rgb(x, y, z)),
                2 => Some([percent(x), percent(y), percent(z)]),
                _ => None,
            };
            if let Some(rgb) = rgb {
                self.palette.0[register] = rgb;
            }
        }
        self.register = register;
        let [r, g, b] = self.palette.0[register];
        self.color = [r, g, b, 0xff];
    }

    /// `"Pan;Pad;Ph;Pv`: pixel aspect ratio and image size.
    fn raster_command(&mut self, room: &mut Room<'_>) {
        if !self.started {
            let (pan, pad) = (self.param(0).max(1), self.param(1).max(1));
            let aspect = pan.saturating_add(pad / 2) / pad;
            self.aspect = aspect.clamp(1, MAX_ASPECT);
        }
        let w = self.param(2).min(MAX_SIZE);
        let h = self.param(3).saturating_mul(self.aspect).min(MAX_SIZE);
        let w = w.max(self.declared.0);
        let h = h.max(self.declared.1);
        // A size the budget cannot hold is ignored.
        if self.canvas.fits(w, h) {
            self.declared = (w, h);
            if !self.started {
                // Allocate once for the whole image, down to the end of
                // the band the last declared row is in: sixels fill
                // whole bands, and growing the canvas for the last one
                // would reallocate (and copy) the whole image.
                let band = 6 * self.aspect;
                let rows = h.div_ceil(band).saturating_mul(band).min(MAX_SIZE);
                let rows = if self.canvas.fits(w, rows) { rows } else { h };
                self.canvas.reserve(w, rows, true, room);
            }
        }
    }

    /// Draw the sixel `bits` `count` times at the current position.
    fn sixel(&mut self, bits: u8, count: u32, room: &mut Room<'_>) {
        self.started = true;
        let x0 = self.x;
        let x1 = x0.saturating_add(count).min(MAX_SIZE);
        self.x = x1;
        if bits == 0 || x0 >= x1 {
            return;
        }
        let top = self.band;
        // Rows down to the lowest pixel set (bit 0 is the top one).
        let rows = 8 - bits.leading_zeros();
        let bottom = top.saturating_add(rows * self.aspect).min(MAX_SIZE);
        if top >= bottom {
            return;
        }
        let work = u64::from(x1 - x0) * u64::from(bits.count_ones() * self.aspect);
        if !self.canvas.reserve(x1, bottom, false, room)
            || self.work + work > self.canvas.work_budget()
            || work > self.canvas.credit
        {
            return;
        }
        self.work += work;
        self.canvas.credit -= work;
        for bit in 0..6 {
            if bits & (1 << bit) == 0 {
                continue;
            }
            let y0 = top + bit * self.aspect;
            for y in y0..(y0 + self.aspect).min(bottom) {
                self.canvas.fill(y, x0, x1, self.color);
            }
        }
        let c = &mut self.canvas;
        c.width = c.width.max(x1);
        c.height = c.height.max(bottom);
    }

    /// The palette as the image left it.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Finish the image: `None` if nothing was drawn. Pixels no sixel set
    /// get colour register 0 unless the background is transparent. The
    /// size declared with raster attributes is kept if `room` allows.
    pub fn finish(&mut self, room: &mut Room<'_>) -> Option<Image> {
        // A command at the very end of the data.
        match self.state {
            State::Color => self.color_command(),
            State::Raster => self.raster_command(room),
            State::Ground | State::Repeat => {}
        }
        self.state = State::Ground;
        let canvas = &mut self.canvas;
        let (mut w, mut h) = (
            canvas.width.max(self.declared.0),
            canvas.height.max(self.declared.1),
        );
        if canvas.may_take(w, h, room) {
            canvas.credit -= canvas.growth(w, h);
        } else {
            (w, h) = (canvas.width, canvas.height);
        }
        if w == 0 || h == 0 {
            return None;
        }
        let mut rgba = canvas.take(w, h);
        let opaque = if self.transparent {
            rgba.as_chunks::<4>().0.iter().all(|px| px[3] != 0)
        } else {
            let [r, g, b] = self.palette.0[0];
            for px in rgba.as_chunks_mut::<4>().0 {
                if px[3] == 0 {
                    *px = [r, g, b, 0xff];
                }
            }
            true
        };
        Some(Image {
            width: w,
            height: h,
            rgba,
            opaque,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Room for any canvas the budget allows.
    fn any(_held: usize, _more: usize) -> bool {
        true
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn decode_with(p2: u16, settings: &Settings, data: &[u8]) -> Option<Image> {
        let mut d = Decoder::new(p2, settings, 64 << 20);
        d.feed(data, &mut any);
        d.finish(&mut any)
    }

    fn decode(data: &[u8]) -> Option<Image> {
        decode_with(0, &Settings::default(), data)
    }

    fn px(img: &Image, x: u32, y: u32) -> [u8; 4] {
        let i = (y * img.width + x) as usize * 4;
        img.rgba[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn one_sixel_is_a_column_of_six_pixels() {
        // `~` = all six bits; register 1 set to red.
        let img = decode(b"#1;2;100;0;0~").unwrap();
        assert_eq!((img.width, img.height), (1, 6));
        for y in 0..6 {
            assert_eq!(px(&img, 0, y), RED);
        }
    }

    #[test]
    fn bits_map_to_rows_top_down() {
        // `@` = 0b000001 (top pixel only), `_` = 0b100000 (bottom only).
        let img = decode_with(1, &Settings::default(), b"#1;2;100;0;0@_").unwrap();
        assert_eq!((img.width, img.height), (2, 6));
        assert_eq!(px(&img, 0, 0), RED);
        assert_eq!(px(&img, 0, 1)[3], 0, "transparent background");
        assert_eq!(px(&img, 1, 5), RED);
        assert_eq!(px(&img, 1, 0)[3], 0);
        assert!(!img.opaque);
    }

    #[test]
    fn repeat_and_new_line() {
        let img = decode(b"#1;2;100;0;0!5~-#2;2;0;0;100!3~").unwrap();
        assert_eq!((img.width, img.height), (5, 12));
        assert_eq!(px(&img, 4, 0), RED);
        assert_eq!(px(&img, 2, 11), BLUE);
        // Unset pixels get register 0 (black) with an opaque background.
        assert_eq!(px(&img, 4, 11), [0, 0, 0, 255]);
        assert!(img.opaque);
    }

    #[test]
    fn carriage_return_overdraws() {
        let img = decode(b"#1;2;100;0;0~~$#2;2;0;0;100~").unwrap();
        assert_eq!(px(&img, 0, 0), BLUE);
        assert_eq!(px(&img, 1, 0), RED);
    }

    #[test]
    fn hls_colours_use_dec_hues() {
        assert_eq!(hls_to_rgb(0, 50, 100), [0, 0, 255], "0° is blue");
        assert_eq!(hls_to_rgb(120, 50, 100), [255, 0, 0], "120° is red");
        assert_eq!(hls_to_rgb(240, 50, 100), [0, 255, 0], "240° is green");
        assert_eq!(hls_to_rgb(77, 100, 30), [255, 255, 255]);
        assert_eq!(hls_to_rgb(77, 50, 0), [128, 128, 128]);
        let img = decode(b"#5;1;120;50;100~").unwrap();
        assert_eq!(px(&img, 0, 0), RED);
    }

    #[test]
    fn default_palette_is_the_vt340_one() {
        // Register 3 (the default) is the VT340's green.
        let img = decode(b"~").unwrap();
        assert_eq!(px(&img, 0, 0), [51, 204, 51, 255]);
        let img = decode(b"#7~").unwrap();
        assert_eq!(px(&img, 0, 0), [135, 135, 135, 255]);
    }

    #[test]
    fn raster_attributes_size_the_image() {
        let img = decode(b"\"1;1;8;10#1;2;100;0;0~").unwrap();
        assert_eq!((img.width, img.height), (8, 10));
        assert_eq!(px(&img, 7, 9), [0, 0, 0, 255]);
        // Drawing past the declared size grows the image.
        let img = decode(b"\"1;1;2;2!4~").unwrap();
        assert_eq!((img.width, img.height), (4, 6));
    }

    #[test]
    fn raster_aspect_ratio_stretches_rows() {
        let img = decode(b"\"2;1;1;6#1;2;100;0;0@").unwrap();
        assert_eq!((img.width, img.height), (1, 12));
        assert_eq!(px(&img, 0, 0), RED);
        assert_eq!(px(&img, 0, 1), RED);
        assert_eq!(px(&img, 0, 2), [0, 0, 0, 255]);
        // Wide pixels and zeros are treated as square.
        let img = decode(b"\"1;3;1;1~").unwrap();
        assert_eq!(img.height, 6);
        let img = decode(b"\"0;0;1;1~").unwrap();
        assert_eq!(img.height, 6);
    }

    #[test]
    fn transparent_background() {
        let img = decode_with(1, &Settings::default(), b"\"1;1;4;6#1;2;100;0;0@").unwrap();
        assert_eq!((img.width, img.height), (4, 6));
        assert_eq!(px(&img, 3, 3), [0, 0, 0, 0]);
        assert!(!img.opaque);
        // Fully drawn: opaque after all.
        let img = decode_with(1, &Settings::default(), b"~~").unwrap();
        assert!(img.opaque);
    }

    #[test]
    fn background_is_register_0_as_the_image_left_it() {
        let img = decode(b"\"1;1;1;6#0;2;0;0;100#1;2;100;0;0@").unwrap();
        assert_eq!(px(&img, 0, 1), BLUE);
    }

    #[test]
    fn registers_wrap_around() {
        let img = decode(b"#1025;2;100;0;0#1~").unwrap();
        assert_eq!(px(&img, 0, 0), RED);
        let settings = Settings {
            registers: 16,
            ..Settings::default()
        };
        let img = decode_with(0, &settings, b"#17;2;0;0;100#1~").unwrap();
        assert_eq!(px(&img, 0, 0), BLUE);
    }

    #[test]
    fn shared_palette_carries_over() {
        let mut settings = Settings {
            private_registers: false,
            ..Settings::default()
        };
        let mut d = Decoder::new(0, &settings, 1 << 20);
        d.feed(b"#9;2;100;0;0~", &mut any);
        d.finish(&mut any).unwrap();
        settings.shared = d.palette().clone();
        let img = decode_with(0, &settings, b"#9~").unwrap();
        assert_eq!(px(&img, 0, 0), RED);
        // Private registers start from the defaults.
        settings.private_registers = true;
        let img = decode_with(0, &settings, b"#9~").unwrap();
        assert_ne!(px(&img, 0, 0), RED);
    }

    #[test]
    fn out_of_range_colours_are_clamped() {
        let img = decode(b"#1;2;999;0;0~").unwrap();
        assert_eq!(px(&img, 0, 0), RED);
        let img = decode(b"#1;1;99999;999;999~").unwrap();
        assert_eq!(px(&img, 0, 0)[3], 255);
    }

    #[test]
    fn spaces_and_controls_are_ignored() {
        let a = decode(b"#1;2;100;0;0!3~-~").unwrap();
        let b = decode(b"#1; 2;\r\n100;0;0 ! 3\n~\r\n-~").unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn split_anywhere_decodes_the_same() {
        let data = b"\"1;1;5;8#1;2;100;0;0!3~$#2;1;0;50;100@A-!2N";
        let whole = decode(data).unwrap();
        for split in 0..data.len() {
            let mut d = Decoder::new(0, &Settings::default(), 1 << 20);
            d.feed(&data[..split], &mut any);
            d.feed(&data[split..], &mut any);
            assert_eq!(d.finish(&mut any).unwrap(), whole, "split at {split}");
        }
    }

    #[test]
    fn nothing_drawn_is_no_image() {
        assert!(decode(b"").is_none());
        assert!(decode(b"#1;2;1;2;3$-").is_none());
        assert!(decode(b"???").is_none(), "blank sixels set nothing");
    }

    #[test]
    fn garbage_does_not_panic() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        for _ in 0..200 {
            let data: Vec<u8> = (0..400)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let chars = b"0123456789;#!\"$-?@~_ABZz\x00\x1b\xff";
                    chars[(seed % chars.len() as u64) as usize]
                })
                .collect();
            let mut d = Decoder::new(0, &Settings::default(), 1 << 20);
            d.feed(&data, &mut any);
            if let Some(img) = d.finish(&mut any) {
                assert_eq!(img.rgba.len(), img.width as usize * img.height as usize * 4);
            }
        }
    }

    #[test]
    fn huge_numbers_saturate() {
        let img = decode(b"!99999999999999999999~").unwrap();
        assert_eq!(img.width, MAX_SIZE);
        let img = decode(b"#99999999999999999;2;100;0;0~").unwrap();
        assert_eq!(img.width, 1);
        let img = decode(b"\"1;1;99999999999;99999999999~").unwrap();
        assert!(img.width <= MAX_SIZE && img.height <= MAX_SIZE);
    }

    #[test]
    fn size_is_capped() {
        // Bands past the bottom limit are dropped.
        let mut data = Vec::new();
        for _ in 0..(MAX_SIZE / 6 + 10) {
            data.extend_from_slice(b"~-");
        }
        let mut d = Decoder::new(0, &Settings::default(), usize::MAX);
        d.feed(&data, &mut any);
        let img = d.finish(&mut any).unwrap();
        assert_eq!((img.width, img.height), (1, MAX_SIZE));
    }

    /// `finish` lays the canvas out again in place: every pixel must end
    /// up where copying them one by one puts it.
    #[test]
    fn finish_keeps_every_pixel_where_it_was() {
        let cases: [&[u8]; 6] = [
            // Grown in steps: allocated wider and taller than drawn.
            b"#1!7~-#2!3~$#3!5F",
            // Declared, then drawn less.
            b"\"1;1;5;4#1!3~",
            // Declared after drawing: wider and taller than allocated.
            b"#1!3~-#2!2~\"1;1;100;20#3",
            // Grown wider than the first allocation.
            b"#1!70~-!2~$#2!80N",
            // Exactly the declared size.
            b"\"1;1;8;12#1!8~-#2!8~",
            // Declared shorter than drawn.
            b"\"1;1;4;3#1!4~-!4~",
        ];
        for data in cases {
            // A transparent background leaves unset pixels as they are.
            let mut d = Decoder::new(1, &Settings::default(), 64 << 20);
            d.feed(data, &mut any);
            let canvas = d.canvas.clone();
            let img = d.finish(&mut any).unwrap();
            for y in 0..img.height {
                for x in 0..img.width {
                    let want = if x < canvas.stride && y < canvas.rows {
                        let i = (y * canvas.stride + x) as usize * 4;
                        canvas.pixels[i..i + 4].try_into().unwrap()
                    } else {
                        [0; 4]
                    };
                    assert_eq!(px(&img, x, y), want, "{data:?} at {x},{y}");
                }
            }
            assert_eq!(img.rgba.len(), img.rgba.capacity(), "{data:?}");
        }
    }

    /// The canvas asks before it grows, for what it grows by, and stays
    /// within what it is given.
    #[test]
    fn canvas_grows_only_into_the_room_given() {
        use std::cell::Cell;
        for budget in [0, 5_000, 50_000, 200_000] {
            let given = Cell::new(0);
            let mut room = |held: usize, more: usize| {
                assert_eq!(held, given.get(), "holds what it was given");
                let ok = given.get() + more <= budget;
                if ok {
                    given.set(given.get() + more);
                }
                ok
            };
            let mut d = Decoder::new(0, &Settings::default(), 64 << 20);
            for _ in 0..40 {
                d.feed(b"#1!150~-", &mut room);
            }
            d.feed(b"\"1;1;300;300", &mut room);
            let img = d.finish(&mut room);
            assert!(given.get() <= budget);
            if let Some(img) = img {
                assert!(img.rgba.capacity() <= given.get(), "budget {budget}");
            }
        }
    }

    /// The image keeps the canvas allocation: finishing a big sixel does
    /// not briefly need twice its memory.
    #[test]
    fn finish_reuses_the_canvas_allocation() {
        let mut d = Decoder::new(0, &Settings::default(), 64 << 20);
        d.feed(b"\"1;1;100;60#1", &mut any);
        for _ in 0..10 {
            d.feed(b"!100~-", &mut any);
        }
        let canvas = d.canvas.pixels.as_ptr();
        let img = d.finish(&mut any).unwrap();
        assert_eq!((img.width, img.height), (100, 60));
        assert_eq!(img.rgba.as_ptr(), canvas);
    }

    /// A declared height that is not a whole number of bands takes one
    /// allocation all the same, whichever rows the last band sets.
    #[test]
    fn a_declared_size_allocates_once() {
        for (last, height) in [(b'~', 66), (b'@', 62)] {
            let mut d = Decoder::new(0, &Settings::default(), 64 << 20);
            d.feed(b"\"1;1;100;62#1", &mut any);
            let canvas = d.canvas.pixels.as_ptr();
            for _ in 0..10 {
                d.feed(b"!100~-", &mut any);
            }
            d.feed(&[b'!', b'1', b'0', b'0', last], &mut any);
            assert_eq!(d.canvas.pixels.as_ptr(), canvas, "grown for the last band");
            let img = d.finish(&mut any).unwrap();
            assert_eq!((img.width, img.height), (100, height));
            assert_eq!(img.rgba.as_ptr(), canvas, "copied when finished");
        }
    }

    #[test]
    fn allocation_stays_within_the_budget() {
        let mut d = Decoder::new(0, &Settings::default(), 4000);
        // A declared size larger than the budget is ignored.
        d.feed(b"\"1;1;1000;1000", &mut any);
        d.feed(b"!20~-!20~-!20~", &mut any);
        assert!(d.canvas.pixels.len() <= 4000);
        let img = d.finish(&mut any).unwrap();
        assert!(img.rgba.len() <= 4000);
        // Wider than the budget allows: dropped.
        let mut d = Decoder::new(0, &Settings::default(), 400);
        d.feed(b"!200~", &mut any);
        assert!(d.finish(&mut any).is_none());
    }

    #[test]
    fn pixel_writes_are_bounded() {
        let mut d = Decoder::new(0, &Settings::default(), 64 << 20);
        d.feed(b"!100~", &mut any);
        assert_eq!(d.work, 600);
        // Out of work: further sixels are dropped.
        d.work = d.canvas.work_budget() - 10;
        d.feed(b"-#1;2;100;0;0!100~", &mut any);
        let img = d.finish(&mut any).unwrap();
        assert_eq!((img.width, img.height), (100, 6));
    }

    /// Drawing over the same band again and again costs in proportion to
    /// the canvas, not to the data: a few kilobytes of repeats at the
    /// largest aspect ratio cannot cost billions of pixel writes.
    #[test]
    fn overdrawing_a_band_is_bounded_by_the_canvas() {
        let mut d = Decoder::new(0, &Settings::default(), 64 << 20);
        d.feed(b"\"10;1;10000;6", &mut any);
        for _ in 0..1000 {
            d.feed(b"#1!10000~$", &mut any);
        }
        let canvas = u64::from(d.canvas.stride) * u64::from(d.canvas.rows);
        assert_eq!(canvas, 10_000 * 60);
        assert!(d.work <= MIN_WORK + OVERDRAW * canvas, "{} writes", d.work);
        // A real image of that size still gets every pixel drawn.
        let mut d = Decoder::new(0, &Settings::default(), 64 << 20);
        d.feed(b"\"1;1;2000;600", &mut any);
        for _ in 0..100 {
            d.feed(b"#1!1000~#2!1000~-", &mut any);
        }
        assert_eq!(d.work, 2000 * 600);
    }

    /// Images cost work in proportion to their data: past the reserve, a
    /// declared size the data has not paid for is not allocated, and
    /// sixels are drawn only as far as the credit goes.
    #[test]
    fn work_is_paid_for_by_the_data() {
        let mut d = Decoder::new(0, &Settings::default(), 1 << 30).with_credit(0);
        d.feed(b"\"1;1;1000;1000#1!10~", &mut any);
        assert!(d.canvas.pixels.len() < 1000 * 1000 * 4);
        let img = d.finish(&mut any).unwrap();
        assert_eq!((img.width, img.height), (10, 6));
        // Repeats drawn over and over stop when the credit runs out.
        let mut d = Decoder::new(0, &Settings::default(), 1 << 30).with_credit(0);
        d.feed(b"\"1;1;4000;6", &mut any);
        let mut fed = 13;
        for _ in 0..1000 {
            d.feed(b"!4000~$", &mut any);
            fed += 7;
        }
        let spent = area(d.canvas.stride, d.canvas.rows) + d.work;
        assert!(spent <= CREDIT_PER_BYTE * fed, "{spent} for {fed} bytes");
        // The reserve pays for a big image drawn in a few bytes.
        let mut d = Decoder::new(0, &Settings::default(), 1 << 30);
        d.feed(b"\"1;1;4000;3000#1!4000~", &mut any);
        let img = d.finish(&mut any).unwrap();
        assert_eq!((img.width, img.height), (4000, 3000));
    }
}
