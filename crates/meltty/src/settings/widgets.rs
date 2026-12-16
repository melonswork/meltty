//! The controls of the settings window, drawn into a [`Canvas`]: text,
//! switches, buttons, dropdowns, text fields with their caret and
//! selection, key combo chips and the focus ring.
//!
//! All sizes are logical pixels times the scale factor, rounded to whole
//! pixels so edges stay crisp.

use meltty_render::{AtlasReset, Color, Quad, Rect, Renderer};

use super::draw::{Canvas, Palette, TextOpts, TextStyle, UiFont, mix};
use super::text_field::TextField;

/// Height of buttons, fields and dropdowns, logical pixels.
pub const CONTROL_H: f32 = 28.0;
/// Corner radius of controls, logical pixels.
pub const RADIUS: f32 = 6.0;
/// Inner horizontal padding of fields and buttons, logical pixels.
pub const PAD: f32 = 9.0;

/// What a frame draws with.
pub struct Painter<'a> {
    /// The interface font.
    pub font: &'a mut UiFont,
    /// The renderer (for the glyph atlas).
    pub renderer: &'a mut Renderer,
    /// The display list.
    pub canvas: &'a mut Canvas,
    /// The colours.
    pub pal: Palette,
    /// Physical pixels per logical pixel.
    pub s: f32,
}

/// How a control looks right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    /// Under the pointer.
    pub hover: bool,
    /// Has the keyboard focus.
    pub focus: bool,
    /// Held down or open.
    pub active: bool,
    /// Its value is invalid.
    pub error: bool,
}

impl Painter<'_> {
    /// Logical pixels to whole physical pixels.
    pub fn px(&self, v: f32) -> f32 {
        (v * self.s).round()
    }

    /// The height of a line of `style` text.
    pub fn line(&self, style: TextStyle) -> f32 {
        self.font.line_height(style)
    }

    /// The width of `text`.
    pub fn width(&mut self, text: &str, style: TextStyle) -> f32 {
        self.font.width(text, style)
    }

    /// Text with its line box's top-left corner at `(x, top)`.
    pub fn text(
        &mut self,
        x: f32,
        top: f32,
        text: &str,
        opts: TextOpts,
    ) -> Result<f32, AtlasReset> {
        self.canvas
            .text(self.font, self.renderer, x, top, text, opts)
    }

    /// Text centred vertically in `rect`, from its left edge.
    pub fn text_in(&mut self, rect: Rect, text: &str, opts: TextOpts) -> Result<f32, AtlasReset> {
        let top = (rect.y + (rect.height - self.line(opts.style)) / 2.0).round();
        self.text(rect.x, top, text, opts)
    }

    /// Text centred in `rect`.
    pub fn text_centred(
        &mut self,
        rect: Rect,
        text: &str,
        opts: TextOpts,
    ) -> Result<(), AtlasReset> {
        let w = self.width(text, opts.style);
        let x = (rect.x + (rect.width - w) / 2.0).round();
        let r = Rect::new(x, rect.y, w, rect.height);
        self.text_in(r, text, opts)?;
        Ok(())
    }

    /// A rounded rectangle.
    pub fn rounded(&mut self, rect: Rect, color: Color, radius: f32) {
        self.canvas
            .quad(Quad::new(rect, color).with_corner_radius(self.px(radius)));
    }

    /// A rounded rectangle with a one-pixel border.
    pub fn bordered(&mut self, rect: Rect, fill: Color, border: Color, radius: f32) {
        let width = self.px(1.0).max(1.0);
        self.canvas.quad(
            Quad::new(rect, fill)
                .with_corner_radius(self.px(radius))
                .with_border(width, border),
        );
    }

    /// The focus ring around `rect`.
    pub fn focus_ring(&mut self, rect: Rect, radius: f32) {
        let gap = self.px(2.0);
        let width = self.px(2.0).max(1.0);
        let ring = rect.inflate(gap);
        self.canvas.overlay(
            Quad::new(ring, Color::TRANSPARENT)
                .with_corner_radius(self.px(radius) + gap)
                .with_border(width, self.pal.accent),
        );
    }

    /// A horizontal line.
    pub fn hline(&mut self, x: f32, y: f32, width: f32, color: Color) {
        let h = self.px(1.0).max(1.0);
        self.canvas.rect(Rect::new(x, y, width, h), color);
    }

    /// An on/off switch.
    pub fn switch(&mut self, rect: Rect, on: bool, state: State) {
        let pal = self.pal;
        let track = if on {
            pal.accent
        } else {
            mix(pal.control, pal.text, if pal.light { 0.18 } else { 0.22 })
        };
        let track = if state.hover {
            mix(track, pal.text, 0.08)
        } else {
            track
        };
        let radius = rect.height / 2.0;
        self.canvas
            .quad(Quad::new(rect, track).with_corner_radius(radius));
        let inset = self.px(2.0);
        let d = rect.height - 2.0 * inset;
        let x = if on {
            rect.right() - inset - d
        } else {
            rect.x + inset
        };
        let knob = Rect::new(x, rect.y + inset, d, d);
        let white = if on { pal.on_accent } else { Color::WHITE };
        self.canvas
            .quad(Quad::new(knob, white).with_corner_radius(d / 2.0));
        if state.focus {
            self.focus_ring(rect, rect.height / 2.0 / self.s);
        }
    }

    /// A push button with a label.
    pub fn button(
        &mut self,
        rect: Rect,
        label: &str,
        state: State,
        primary: bool,
    ) -> Result<(), AtlasReset> {
        let pal = self.pal;
        let (fill, text) = if primary {
            (pal.accent, pal.on_accent)
        } else {
            (pal.control, pal.text)
        };
        let fill = if state.active {
            mix(fill, pal.text, 0.16)
        } else if state.hover {
            mix(fill, pal.text, 0.08)
        } else {
            fill
        };
        self.bordered(rect, fill, pal.border, RADIUS);
        self.text_centred(rect, label, TextOpts::new(TextStyle::Body, text))?;
        if state.focus {
            self.focus_ring(rect, RADIUS);
        }
        Ok(())
    }

    /// A small square button with a symbol (steppers, reset, remove).
    pub fn icon_button(
        &mut self,
        rect: Rect,
        symbol: &str,
        state: State,
        color: Color,
    ) -> Result<(), AtlasReset> {
        let pal = self.pal;
        if state.hover || state.active {
            let fill = if state.active {
                mix(pal.hover, pal.text, 0.1)
            } else {
                pal.hover
            };
            self.rounded(rect, fill, RADIUS / 1.5);
        }
        self.text_centred(rect, symbol, TextOpts::new(TextStyle::Body, color))?;
        if state.focus {
            self.focus_ring(rect, RADIUS / 1.5);
        }
        Ok(())
    }

    /// A dropdown: the chosen item's label and a chevron.
    pub fn dropdown(
        &mut self,
        rect: Rect,
        label: &str,
        placeholder: bool,
        state: State,
    ) -> Result<(), AtlasReset> {
        let pal = self.pal;
        let fill = if state.hover || state.active {
            mix(pal.control, pal.text, 0.06)
        } else {
            pal.control
        };
        let border = if state.error { pal.error } else { pal.border };
        self.bordered(rect, fill, border, RADIUS);
        let pad = self.px(PAD);
        let chevron = self.px(18.0);
        let inner = Rect::new(
            rect.x + pad,
            rect.y,
            rect.width - 2.0 * pad - chevron,
            rect.height,
        );
        let color = if placeholder { pal.faint } else { pal.text };
        self.text_in(
            inner,
            label,
            TextOpts::new(TextStyle::Body, color).max_width(inner.width),
        )?;
        let c = Rect::new(rect.right() - pad - chevron, rect.y, chevron, rect.height);
        self.text_centred(c, "⌄", TextOpts::new(TextStyle::Body, pal.dim))?;
        if state.focus {
            self.focus_ring(rect, RADIUS);
        }
        Ok(())
    }

    /// A text field. With `edit`, the field being edited (its caret,
    /// selection and composed text); else `text`, or `placeholder` when
    /// empty. Returns where the text starts and its caret positions (for
    /// clicks), when editing.
    #[allow(clippy::too_many_arguments)]
    pub fn field(
        &mut self,
        rect: Rect,
        text: &str,
        placeholder: &str,
        edit: Option<&TextField>,
        scroll: &mut f32,
        state: State,
    ) -> Result<FieldLayout, AtlasReset> {
        let pal = self.pal;
        let fill = if edit.is_some() {
            pal.background
        } else {
            pal.control
        };
        // The field being typed in has the accent border (its focus
        // indicator, as in Zed and macOS).
        let border = if state.error {
            pal.error
        } else if edit.is_some() {
            pal.accent
        } else if state.hover {
            mix(pal.border, pal.text, 0.2)
        } else {
            pal.border
        };
        self.bordered(rect, fill, border, RADIUS);
        let pad = self.px(PAD);
        let inner = Rect::new(
            rect.x + pad,
            rect.y,
            (rect.width - 2.0 * pad).max(0.0),
            rect.height,
        );
        let style = TextStyle::Body;
        let shown = edit.map_or(text, TextField::text);
        let (display, preedit_at) = match edit.and_then(|e| e.preedit().map(|p| (e.cursor(), p))) {
            Some((at, preedit)) => {
                let mut s = shown.to_owned();
                s.insert_str(at, preedit);
                (s, Some((at, at + preedit.len())))
            }
            None => (shown.to_owned(), None),
        };
        let carets = self.font.carets(&display, style);
        let x_of = |at: usize| {
            carets
                .iter()
                .rev()
                .find(|(b, _)| *b <= at)
                .map_or(0.0, |&(_, x)| x)
        };
        let total = carets.last().map_or(0.0, |&(_, x)| x);
        let mut caret_x = None;
        if let Some(e) = edit {
            let at = preedit_at.map_or(e.cursor(), |(_, end)| end);
            let cx = x_of(at);
            // Keep the caret in view.
            if cx - *scroll > inner.width {
                *scroll = cx - inner.width;
            } else if cx < *scroll {
                *scroll = cx;
            }
            *scroll = scroll.clamp(0.0, (total - inner.width).max(0.0));
            caret_x = Some(cx);
        } else {
            *scroll = 0.0;
        }
        let origin = inner.x - *scroll;
        let line = self.line(style);
        let top = (rect.y + (rect.height - line) / 2.0).round();
        if let Some(sel) = edit.and_then(TextField::selection) {
            let x0 = origin + x_of(sel.start);
            let x1 = origin + x_of(sel.end);
            let sel_rect =
                Rect::from_edges(x0.max(inner.x), top, x1.min(inner.right()), top + line);
            self.canvas
                .rect(sel_rect, mix(pal.background, pal.accent, 0.35));
        }
        if display.is_empty() {
            if !placeholder.is_empty() {
                self.text(
                    inner.x,
                    top,
                    placeholder,
                    TextOpts::new(style, pal.faint).max_width(inner.width),
                )?;
            }
        } else {
            let opts = if edit.is_some() {
                TextOpts::new(style, pal.text).clip(inner)
            } else {
                TextOpts::new(style, pal.text).max_width(inner.width)
            };
            self.text(origin, top, &display, opts)?;
        }
        if let Some((start, end)) = preedit_at {
            let x0 = origin + x_of(start);
            let x1 = origin + x_of(end);
            let y = top + line - self.px(2.0);
            let r = Rect::from_edges(
                x0.max(inner.x),
                y,
                x1.min(inner.right()),
                y + self.px(1.0).max(1.0),
            );
            self.canvas.rect(r, pal.text);
        }
        let mut ime = None;
        if let Some(cx) = caret_x {
            let x = (origin + cx).round().clamp(inner.x, inner.right());
            let w = self.px(1.5).max(1.0);
            let caret = Rect::new(x, top, w, line);
            self.canvas.overlay(Quad::new(caret, pal.accent));
            ime = Some(caret);
        }
        if state.focus {
            self.focus_ring(rect, RADIUS);
        }
        Ok(FieldLayout {
            origin,
            carets: if edit.is_some() && preedit_at.is_none() {
                carets
            } else {
                Vec::new()
            },
            caret: ime,
        })
    }

    /// A key combo chip.
    pub fn chip(&mut self, x: f32, y: f32, label: &str, state: State) -> Result<Rect, AtlasReset> {
        let pal = self.pal;
        let pad = self.px(7.0);
        let h = self.px(22.0);
        let w = self.width(label, TextStyle::Body) + 2.0 * pad;
        let rect = Rect::new(x, y, w.round(), h);
        let fill = if state.active {
            mix(pal.background, pal.accent, 0.3)
        } else if state.hover {
            mix(pal.control, pal.text, 0.08)
        } else {
            pal.control
        };
        let border = if state.error { pal.error } else { pal.border };
        self.bordered(rect, fill, border, 5.0);
        self.text_centred(rect, label, TextOpts::new(TextStyle::Body, pal.text))?;
        if state.focus {
            self.focus_ring(rect, 5.0);
        }
        Ok(rect)
    }

    /// The width a chip for `label` takes.
    pub fn chip_width(&mut self, label: &str) -> f32 {
        (self.width(label, TextStyle::Body) + 2.0 * self.px(7.0)).round()
    }

    /// A colour swatch.
    pub fn swatch(&mut self, rect: Rect, color: Option<Color>, state: State) {
        let pal = self.pal;
        match color {
            Some(c) => self.bordered(rect, c, mix(pal.border, pal.text, 0.15), RADIUS),
            None => {
                // Unset: an empty square with a diagonal hint.
                self.bordered(rect, pal.background, pal.border, RADIUS);
                let t = self.px(1.5).max(1.0);
                let r = Rect::new(
                    rect.x + rect.width / 2.0 - t / 2.0,
                    rect.y + self.px(5.0),
                    t,
                    rect.height - self.px(10.0),
                );
                self.canvas.rect(r, pal.faint);
            }
        }
        if state.focus {
            self.focus_ring(rect, RADIUS);
        }
    }
}

/// Where a drawn field's text is, to turn clicks into caret positions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldLayout {
    /// The x of the text's start (scrolled).
    pub origin: f32,
    /// Caret positions: `(byte offset, x from the start)`; empty when the
    /// field is not being edited.
    pub carets: Vec<(usize, f32)>,
    /// The caret, for the input method's candidate window.
    pub caret: Option<Rect>,
}

impl FieldLayout {
    /// The caret position nearest to `x`.
    pub fn offset_at(&self, x: f32) -> usize {
        let x = x - self.origin;
        let mut best = (0, f32::INFINITY);
        for &(at, cx) in &self.carets {
            let d = (cx - x).abs();
            if d < best.1 {
                best = (at, d);
            }
        }
        best.0
    }
}

/// Greedy word wrap of `text` into lines at most `width` wide (at most
/// `max_lines`, the last one cut by the painter if needed).
pub fn wrap<'t>(
    font: &mut UiFont,
    text: &'t str,
    style: TextStyle,
    width: f32,
    max_lines: usize,
) -> Vec<&'t str> {
    let carets = font.carets(text, style);
    let x_at = |at: usize| {
        carets
            .iter()
            .find(|(b, _)| *b >= at)
            .map_or(carets.last().map_or(0.0, |c| c.1), |c| c.1)
    };
    let mut lines = Vec::new();
    let mut start = 0;
    while start < text.len() && lines.len() + 1 < max_lines {
        let x0 = x_at(start);
        if x_at(text.len()) - x0 <= width {
            break;
        }
        // The last space that still fits.
        let mut cut = None;
        for (i, _) in text[start..].match_indices(' ') {
            let at = start + i;
            if x_at(at) - x0 > width {
                break;
            }
            cut = Some(at);
        }
        let Some(at) = cut.filter(|&at| at > start) else {
            break;
        };
        lines.push(&text[start..at]);
        start = at + 1;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_go_to_the_nearest_caret() {
        let layout = FieldLayout {
            origin: 100.0,
            carets: vec![(0, 0.0), (1, 10.0), (2, 20.0), (3, 26.0)],
            caret: None,
        };
        assert_eq!(layout.offset_at(90.0), 0);
        assert_eq!(layout.offset_at(104.0), 0);
        assert_eq!(layout.offset_at(106.0), 1);
        assert_eq!(layout.offset_at(124.0), 3);
        assert_eq!(layout.offset_at(500.0), 3);
        assert_eq!(FieldLayout::default().offset_at(5.0), 0);
    }
}
