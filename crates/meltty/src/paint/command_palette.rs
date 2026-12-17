//! The command palette: a box at the top of the window, over everything
//! else, with the query field on top and the matching commands under it
//! (their matched letters in the accent colour, their keys as chips at
//! the right, a theme's colours as a strip), in the theme's colours. Its
//! geometry is [`PaletteLayout`]'s, shared with the mouse. Other lists
//! drawn in the box (find in all panes) add toggle chips and a status at
//! the right of the field.

use meltty_config::Config;
use meltty_render::{AtlasReset, Color, Layer, Quad, Rect};
use meltty_term::Rgb;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::cells::{CellPainter, GlyphInst, rgb};
use super::contrast;
use super::overlay::{TextLine, cells, head, mix};
use crate::command_palette::layout::PaletteLayout;
use crate::command_palette::{PaletteView, RowView};
use crate::config::term_rgb;

/// The palette as drawn.
#[derive(Debug, Clone)]
pub struct PalettePaint<'a> {
    /// Where.
    pub layout: PaletteLayout,
    /// What.
    pub view: PaletteView<'a>,
    /// In which colours.
    pub colors: PaletteColors,
}

/// The theme colours the palette is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteColors {
    /// The terminal background.
    pub background: Rgb,
    /// The terminal text.
    pub foreground: Rgb,
    /// Matched letters (the theme's progress colour, usually its blue).
    pub accent: Rgb,
    /// Selected query text.
    pub selection: Rgb,
}

impl PaletteColors {
    /// The colours of `config`.
    pub fn new(config: &Config) -> PaletteColors {
        let colors = &config.colors;
        PaletteColors {
            background: term_rgb(colors.background),
            foreground: term_rgb(colors.foreground),
            accent: term_rgb(colors.progress.normal),
            selection: term_rgb(colors.selection_background),
        }
    }
}

/// The colours of the parts, from the theme's.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shades {
    pub fill: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    pub chip: Rgb,
    pub hover: Rgb,
    pub selected: Rgb,
    pub accent: Rgb,
    /// Text on the accent colour (a lit chip).
    pub on_accent: Rgb,
    pub selection: Rgb,
    pub scrollbar: Rgb,
}

impl Shades {
    pub(super) fn new(c: &PaletteColors) -> Shades {
        let (bg, fg) = (c.background, c.foreground);
        let fill = mix(bg, fg, 0.06);
        let selected = mix(fill, fg, 0.13);
        Shades {
            fill,
            border: mix(bg, fg, 0.22),
            text: fg,
            dim: mix(fill, fg, 0.55),
            chip: mix(fill, fg, 0.1),
            hover: mix(fill, fg, 0.06),
            selected,
            // Readable on the chosen row, so on the others too.
            accent: contrast::ensure(c.accent, selected, 3.0),
            on_accent: contrast::ensure(bg, c.accent, 4.5),
            selection: c.selection,
            scrollbar: mix(fill, fg, 0.28),
        }
    }
}

/// Layers of the shadow under the box, a point apart: many faint ones,
/// so that light themes show a soft edge rather than steps.
const SHADOW_STEPS: usize = 9;

/// Opacity each shadow layer adds, out of 255.
const SHADOW_ALPHA: u8 = 4;

/// Draw the palette.
pub fn paint_palette(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    palette: &PalettePaint<'_>,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let l = &palette.layout;
    let view = &palette.view;
    let shades = Shades::new(&palette.colors);
    let thickness = l.px(1.0).max(1.0);
    paint_shadow(layer, l);
    layer.background_quad(
        Quad::new(l.panel, rgb(shades.fill))
            .with_border(thickness, rgb(shades.border))
            .with_corner_radius(l.radius),
    );
    paint_query(layer, painter, l, view, &shades, glyphs)?;
    // The line between the query and the list.
    layer.background(
        Rect::new(
            l.panel.x + thickness,
            l.field.bottom(),
            l.panel.width - 2.0 * thickness,
            thickness,
        ),
        rgb(shades.border),
    );
    if view.rows.is_empty() {
        let row = l.row(0);
        return paint_text(
            layer,
            painter,
            glyphs,
            (l.text_x, text_top(row, l)),
            &head(view.no_matches, l.cols),
            &[],
            (shades.dim, shades.dim),
        );
    }
    for (i, row) in view.rows.iter().enumerate() {
        let band = if view.selected == Some(i) {
            Some(shades.selected)
        } else if view.hovered == Some(i) {
            Some(shades.hover)
        } else {
            None
        };
        if let Some(color) = band {
            let r = l.row(i);
            let inset = l.px(5.0);
            layer.background_quad(
                Quad::new(
                    Rect::new(r.x + inset, r.y, r.width - 2.0 * inset, r.height),
                    rgb(color),
                )
                .with_corner_radius(l.px(5.0)),
            );
        }
        paint_row(layer, painter, l, i, row, &shades, glyphs)?;
    }
    paint_scrollbar(layer, l, (view.total, view.rows.len(), view.first), &shades);
    Ok(())
}

/// A soft shadow: rounded boxes growing outwards, each a little more
/// transparent, a bit lower than the box.
pub(super) fn paint_shadow(layer: &mut Layer<'_>, l: &PaletteLayout) {
    let step = l.px(1.0).max(1.0);
    let drop = l.px(3.0);
    let alpha = SHADOW_ALPHA;
    for i in (1..=SHADOW_STEPS).rev() {
        let grow = i as f32 * step;
        let rect = Rect::new(
            l.panel.x - grow,
            l.panel.y - grow + drop,
            l.panel.width + 2.0 * grow,
            l.panel.height + 2.0 * grow,
        );
        layer.background_quad(
            Quad::new(rect, Color::rgba(0, 0, 0, alpha)).with_corner_radius(l.radius + grow),
        );
    }
}

/// The top of the text in row rect `row`.
pub(super) fn text_top(row: Rect, l: &PaletteLayout) -> f32 {
    (row.y + (row.height - l.cell.1) / 2.0).round()
}

/// Lay out `text` from `origin` (pixels), the characters whose indexes
/// are in `marks` (sorted) in `colors.1`, the rest in `colors.0`.
pub(super) fn paint_text(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    glyphs: &mut Vec<GlyphInst>,
    origin: (f32, f32),
    text: &str,
    marks: &[usize],
    colors: (Rgb, Rgb),
) -> Result<(), AtlasReset> {
    glyphs.clear();
    let mut col = 0;
    let mut index = 0;
    let mut marks = marks.iter().copied().peekable();
    for g in text.graphemes(true) {
        let n = g.chars().count();
        while marks.next_if(|&m| m < index).is_some() {}
        let marked = marks.peek().is_some_and(|&m| m < index + n);
        let color = if marked { colors.1 } else { colors.0 };
        let width = g.width().clamp(1, 2);
        painter.cluster_glyphs(g, col, width as u8, color, glyphs)?;
        col += width;
        index += n;
    }
    for g in glyphs.iter() {
        layer.glyph(origin.0 + g.x, origin.1 + g.y, g.glyph, g.color);
    }
    Ok(())
}

/// The query field: the query (scrolled to keep the caret in view) with
/// its selection, the input method's text underlined at the caret, the
/// caret; the placeholder when empty.
pub(super) fn paint_query(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    l: &PaletteLayout,
    view: &PaletteView<'_>,
    shades: &Shades,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let (cw, ch) = l.cell;
    let top = text_top(l.field, l);
    let room = paint_field_end(layer, painter, l, view, shades, glyphs)?;
    let caret_width = (cw / 8.0).round().max(1.0);
    let preedit = view.preedit.unwrap_or("");
    if view.query.is_empty() && preedit.is_empty() {
        paint_text(
            layer,
            painter,
            glyphs,
            (l.text_x, top),
            &head(view.placeholder, room),
            &[],
            (shades.dim, shades.dim),
        )?;
        layer.overlay(Rect::new(l.text_x, top, caret_width, ch), rgb(shades.text));
        return Ok(());
    }
    let field = FieldText {
        text: view.query,
        cursor: view.cursor,
        selection: view.selection.clone(),
        preedit,
    };
    let colors = FieldColors {
        text: shades.text,
        selection: shades.selection,
        caret: Some(shades.text),
    };
    paint_field_text(
        layer,
        painter,
        glyphs,
        (l.text_x, top),
        l.cell,
        room,
        &field,
        colors,
    )
}

/// A one-line text field as drawn: its text, the caret and the selection
/// (byte offsets into the text), the text an input method is composing
/// at the caret.
#[derive(Debug, Clone)]
pub(super) struct FieldText<'a> {
    pub text: &'a str,
    pub cursor: usize,
    pub selection: Option<std::ops::Range<usize>>,
    pub preedit: &'a str,
}

/// The colours of a text field: its text, the selection under it and the
/// caret (none: not drawn).
#[derive(Debug, Clone, Copy)]
pub(super) struct FieldColors {
    pub text: Rgb,
    pub selection: Rgb,
    pub caret: Option<Rgb>,
}

/// Draw `field` from `origin` (pixels) in cells `cell` big, at most
/// `room` cells wide, scrolled to keep the caret in view: the selected
/// characters on the selection colour, the input method's text underlined
/// at the caret, the caret.
#[allow(clippy::too_many_arguments)] // The painter's usual state, and the field.
pub(super) fn paint_field_text(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    glyphs: &mut Vec<GlyphInst>,
    origin: (f32, f32),
    cell: (f32, f32),
    room: usize,
    field: &FieldText<'_>,
    colors: FieldColors,
) -> Result<(), AtlasReset> {
    let (cw, ch) = cell;
    let (x0, top) = origin;
    let caret_width = (cw / 8.0).round().max(1.0);
    let preedit = field.preedit;
    let cursor = field.cursor.min(field.text.len());
    let (before, after) = field.text.split_at(cursor);
    // Columns scrolled out at the left so the caret stays in view.
    let caret = cells(before) + cells(preedit);
    let skip = caret.saturating_sub(room.saturating_sub(1));
    let selection = field.selection.clone().unwrap_or(0..0);
    glyphs.clear();
    let mut line = TextLine {
        painter,
        glyphs: &mut *glyphs,
    };
    let mut col = 0usize;
    let mut caret_col = 0;
    let segments = [(before, Some(0)), (preedit, None), (after, Some(cursor))];
    for (i, (text, offset)) in segments.into_iter().enumerate() {
        for (at, g) in text.grapheme_indices(true) {
            let width = g.width().clamp(1, 2);
            let shown = col >= skip && col + width - skip <= room;
            if shown {
                let x = col - skip;
                let selected = offset.is_some_and(|o| selection.contains(&(o + at)));
                if selected {
                    layer.background(
                        Rect::new(x0 + x as f32 * cw, top, width as f32 * cw, ch),
                        rgb(colors.selection),
                    );
                }
                line.text(g, x, colors.text)?;
                if offset.is_none() {
                    line.underline(x..x + width, colors.text)?;
                }
            }
            col += width;
        }
        if i == 1 {
            caret_col = col.saturating_sub(skip);
        }
    }
    for g in line.glyphs.iter() {
        layer.glyph(x0 + g.x, top + g.y, g.glyph, g.color);
    }
    if let Some(color) = colors.caret
        && caret_col <= room
    {
        layer.overlay(
            Rect::new(x0 + caret_col as f32 * cw, top, caret_width, ch),
            rgb(color),
        );
    }
    Ok(())
}

/// The toggle chips at the right of the query field (lit ones in the
/// accent colour) and the status left of them (without chips, at the
/// field's right end). Returns the columns left for the query.
fn paint_field_end(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    l: &PaletteLayout,
    view: &PaletteView<'_>,
    shades: &Shades,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<usize, AtlasReset> {
    if view.chips.is_empty() {
        let room = l.query_cols(&[], view.status);
        let (cw, _) = l.cell;
        let x = l.text_x + (l.cols as f32 - cells(view.status) as f32) * cw;
        if !view.status.is_empty() && x >= l.text_x + room as f32 * cw {
            let top = text_top(l.field, l);
            paint_text(
                layer,
                painter,
                glyphs,
                (x.round(), top),
                view.status,
                &[],
                (shades.dim, shades.dim),
            )?;
        }
        return Ok(room);
    }
    let labels: Vec<&str> = view.chips.iter().map(|c| c.label).collect();
    let rects = l.chips(&labels);
    let Some(first) = rects.first() else {
        return Ok(l.cols);
    };
    let (cw, _) = l.cell;
    let top = text_top(l.field, l);
    for (chip, rect) in view.chips.iter().zip(&rects) {
        let (fill, text) = if chip.on {
            (shades.accent, shades.on_accent)
        } else {
            (shades.chip, shades.dim)
        };
        layer.background_quad(Quad::new(*rect, rgb(fill)).with_corner_radius(l.px(4.0)));
        let x = rect.x + (rect.width - cells(chip.label) as f32 * cw) / 2.0;
        paint_text(
            layer,
            painter,
            glyphs,
            (x.round(), top),
            chip.label,
            &[],
            (text, text),
        )?;
    }
    let room = l.query_cols(&labels, view.status);
    if !view.status.is_empty() {
        let x = first.x - l.px(6.0) - cells(view.status) as f32 * cw;
        if x >= l.text_x + room as f32 * cw {
            paint_text(
                layer,
                painter,
                glyphs,
                (x.round(), top),
                view.status,
                &[],
                (shades.dim, shades.dim),
            )?;
        }
    }
    Ok(room)
}

/// Row `i`: the title, cut to leave room for the key chips or the
/// theme's colours at the right; a header in the dim colour, with a line
/// above it when rows come before it.
fn paint_row(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    l: &PaletteLayout,
    i: usize,
    row: &RowView<'_>,
    shades: &Shades,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let (cw, ch) = l.cell;
    let r = l.row(i);
    let top = text_top(r, l);
    if row.header {
        if i > 0 {
            let thickness = l.px(1.0).max(1.0);
            let inset = l.px(10.0);
            let line = Rect::new(r.x + inset, r.y, r.width - 2.0 * inset, thickness);
            layer.background(line, rgb(shades.border));
        }
        let title = head(row.title, l.cols);
        return paint_text(
            layer,
            painter,
            glyphs,
            (l.text_x, top),
            &title,
            &[],
            (shades.dim, shades.dim),
        );
    }
    let pad = l.px(4.0);
    let gap = l.px(3.0);
    let right = l.text_x + l.cols as f32 * cw;
    // The chips, right to left, or the colours; none if they would leave
    // the title too little room.
    let extra_width: f32 = match (row.swatch, row.color) {
        (Some(_), _) => swatch_size(l).0 + gap,
        (None, Some(_)) => chip_size(l).0 + gap,
        (None, None) => row
            .keys
            .iter()
            .map(|k| cells(k) as f32 * cw + 2.0 * pad + gap)
            .sum(),
    };
    let title_room = right - l.text_x - extra_width - cw;
    let show_extra = extra_width > 0.0 && title_room >= 12.0 * cw;
    let title_cols = if show_extra {
        (title_room / cw).floor().max(0.0) as usize
    } else {
        l.cols
    };
    let show_chips = show_extra && row.swatch.is_none() && row.color.is_none();
    if show_extra && let Some(colors) = row.swatch {
        paint_swatch(layer, l, (right, r.y + r.height / 2.0), colors);
    }
    if show_extra && let Some(color) = row.color {
        paint_color_chip(
            layer,
            l,
            (right, r.y + r.height / 2.0),
            color,
            shades.border,
        );
    }
    let chips_width = extra_width;
    if show_chips {
        let mut x = right - chips_width + gap;
        for key in row.keys {
            let width = cells(key) as f32 * cw + 2.0 * pad;
            let chip = Rect::new(x, top - l.px(1.0), width, ch + l.px(2.0));
            layer.background_quad(Quad::new(chip, rgb(shades.chip)).with_corner_radius(l.px(4.0)));
            paint_text(
                layer,
                painter,
                glyphs,
                (x + pad, top),
                key,
                &[],
                (shades.dim, shades.dim),
            )?;
            x += width + gap;
        }
    }
    let title = head(row.title, title_cols);
    // A cut title ends in "…", which matched nothing.
    let kept = if title.len() == row.title.len() {
        row.marks
    } else {
        let shown = title.chars().count().saturating_sub(1);
        &row.marks[..row.marks.partition_point(|&m| m < shown)]
    };
    paint_text(
        layer,
        painter,
        glyphs,
        (l.text_x, top),
        &title,
        kept,
        (shades.text, shades.accent),
    )
}

/// The size of a theme's colour strip.
fn swatch_size(l: &PaletteLayout) -> (f32, f32) {
    let (dot, gap, pad) = (l.px(9.0), l.px(3.0), l.px(5.0));
    let n = SWATCH_DOTS as f32;
    (n * dot + (n - 1.0) * gap + 2.0 * pad, dot + 2.0 * pad)
}

/// Dots on a theme's colour strip: its text colour and six others.
const SWATCH_DOTS: usize = 7;

/// A theme's colours as the settings window shows them: a box in its
/// background, bordered with a little of its text colour, holding a dot
/// of the text colour and of red, green, yellow, blue, magenta and cyan.
/// Its right edge at `right`, centred on `middle`.
fn paint_swatch(
    layer: &mut Layer<'_>,
    l: &PaletteLayout,
    (right, middle): (f32, f32),
    colors: &[meltty_config::Rgb; 8],
) {
    let colors = colors.map(term_rgb);
    let (width, height) = swatch_size(l);
    let (dot, gap, pad) = (l.px(9.0), l.px(3.0), l.px(5.0));
    let rect = Rect::new(
        right - width,
        (middle - height / 2.0).round(),
        width,
        height,
    );
    let thickness = l.px(1.0).max(1.0);
    layer.background_quad(
        Quad::new(rect, rgb(colors[0]))
            .with_border(thickness, rgb(mix(colors[0], colors[1], 0.25)))
            .with_corner_radius(l.px(4.0)),
    );
    for (i, color) in colors[1..].iter().take(SWATCH_DOTS).enumerate() {
        let x = rect.x + pad + i as f32 * (dot + gap);
        let square = Rect::new(x, rect.y + pad, dot, dot);
        layer.background_quad(Quad::new(square, rgb(*color)).with_corner_radius(l.px(2.0)));
    }
}

/// The size of a colour's chip: as high as a theme's colour strip.
fn chip_size(l: &PaletteLayout) -> (f32, f32) {
    let (_, height) = swatch_size(l);
    (2.0 * height, height)
}

/// A colour to pick (`pane_color`): a rounded box of it, bordered with
/// the palette's border colour so a colour close to the palette's still
/// shows. Its right edge at `right`, centred on `middle`.
fn paint_color_chip(
    layer: &mut Layer<'_>,
    l: &PaletteLayout,
    (right, middle): (f32, f32),
    color: meltty_config::Rgb,
    border: Rgb,
) {
    let (width, height) = chip_size(l);
    let rect = Rect::new(
        right - width,
        (middle - height / 2.0).round(),
        width,
        height,
    );
    let thickness = l.px(1.0).max(1.0);
    layer.background_quad(
        Quad::new(rect, rgb(term_rgb(color)))
            .with_border(thickness, rgb(border))
            .with_corner_radius(l.px(4.0)),
    );
}

/// A thin bar at the right of the list when there are more lines than
/// rows (`total` lines, `shown` of them from line `first`): how far down
/// the rows shown are.
pub(super) fn paint_scrollbar(
    layer: &mut Layer<'_>,
    l: &PaletteLayout,
    (total, shown, first): (usize, usize, usize),
    s: &Shades,
) {
    if total <= shown || total == 0 {
        return;
    }
    let width = l.px(3.0).max(1.0);
    let track = l.list;
    let height = (track.height * shown as f32 / total as f32).max(l.px(16.0));
    let span = track.height - height;
    let last_first = (total - shown) as f32;
    let y = track.y + span * (first as f32 / last_first).min(1.0);
    // In the margin the row bands leave at the right.
    let x = l.panel.right() - l.px(3.5) - width / 2.0;
    layer.background_quad(
        Quad::new(Rect::new(x, y, width, height), rgb(s.scrollbar)).with_corner_radius(width / 2.0),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_accent_stays_readable_on_the_chosen_row() {
        let colors = PaletteColors {
            background: Rgb::new(0x10, 0x10, 0x10),
            foreground: Rgb::new(0xe0, 0xe0, 0xe0),
            accent: Rgb::new(0x20, 0x20, 0x40),
            selection: Rgb::new(0x40, 0x40, 0x40),
        };
        let shades = Shades::new(&colors);
        let ratio = |a: Rgb, b: Rgb| {
            let (a, b) = (contrast::luminance(a), contrast::luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        assert!(ratio(shades.accent, shades.selected) >= 2.9);
        assert!(ratio(shades.on_accent, colors.accent) >= 4.4, "lit chips");
        assert!(ratio(shades.text, shades.fill) > 4.5);
        assert!(ratio(shades.dim, shades.fill) > 2.0);
    }
}
