//! The jump-to-session picker: the command palette's box with rows of
//! two lines (the program and the pane's name or title over its
//! directory and tab, the matched letters in the accent colour; a stripe
//! in the pane's own colour before them), badges at their right
//! (progress, the bell or activity, running, idle or how the last command
//! failed; the remote host and the git branch), and under the box the
//! last lines of the chosen pane's screen. Its geometry is
//! [`SessionLayout`]'s, shared with the mouse.

use meltty_config::Config;
use meltty_render::{AtlasReset, Layer, Quad, Rect};
use meltty_term::Rgb;

use super::cells::{CellPainter, GlyphInst, rgb};
use super::command_palette::{
    PaletteColors, Shades, paint_query, paint_scrollbar, paint_shadow, paint_text, text_top,
};
use super::contrast;
use super::overlay::{cells, head, mix};
use crate::command_palette::PaletteView;
use crate::command_palette::layout::PaletteLayout;
use crate::config::term_rgb;
use crate::sessions::layout::SessionLayout;
use crate::sessions::{SessionRow, SessionsView};
use crate::tabs::Mark;

/// The picker as drawn.
#[derive(Debug, Clone)]
pub struct SessionsPaint<'a> {
    /// Where.
    pub layout: SessionLayout,
    /// What.
    pub view: SessionsView<'a>,
    /// In which colours.
    pub colors: SessionColors,
}

/// The theme colours the picker is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionColors {
    /// The command palette's.
    pub palette: PaletteColors,
    /// A failed command.
    pub red: Rgb,
    /// A program running.
    pub green: Rgb,
    /// The bell.
    pub yellow: Rgb,
}

impl SessionColors {
    /// The colours of `config`.
    pub fn new(config: &Config) -> SessionColors {
        let normal = &config.colors.normal;
        SessionColors {
            palette: PaletteColors::new(config),
            red: term_rgb(normal.red),
            green: term_rgb(normal.green),
            yellow: term_rgb(normal.yellow),
        }
    }
}

/// Fewest columns left for a line's text: badges that would leave less
/// are not drawn.
const MIN_TEXT_COLS: usize = 12;

/// A badge at the right of a line.
struct Badge<'a> {
    text: &'a str,
    /// Characters of `text` the query matched.
    marks: &'a [usize],
    /// The text's colour (marks in the accent colour).
    color: Rgb,
}

/// Draw the picker.
pub fn paint_sessions(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    sessions: &SessionsPaint<'_>,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let l = &sessions.layout.palette;
    let view = &sessions.view;
    let shades = Shades::new(&sessions.colors.palette);
    let thickness = l.px(1.0).max(1.0);
    paint_shadow(layer, l);
    layer.background_quad(
        Quad::new(l.panel, rgb(shades.fill))
            .with_border(thickness, rgb(shades.border))
            .with_corner_radius(l.radius),
    );
    let query = PaletteView {
        query: view.query,
        cursor: view.cursor,
        selection: view.selection.clone(),
        preedit: view.preedit,
        placeholder: view.placeholder,
        no_matches: view.no_matches,
        rows: Vec::new(),
        selected: None,
        hovered: None,
        first: 0,
        total: 0,
        chips: Vec::new(),
        status: "",
    };
    paint_query(layer, painter, l, &query, &shades, glyphs)?;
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
        paint_text(
            layer,
            painter,
            glyphs,
            (l.text_x, text_top(l.row(0), l)),
            &head(view.no_matches, l.cols),
            &[],
            (shades.dim, shades.dim),
        )?;
    }
    let tones = Tones::new(&sessions.colors, &shades);
    for (i, row) in view.rows.iter().enumerate() {
        let band = if view.selected == Some(i) {
            Some(shades.selected)
        } else if view.hovered == Some(i) {
            Some(shades.hover)
        } else {
            None
        };
        let r = l.row(i);
        let inset = l.px(5.0);
        if let Some(color) = band {
            layer.background_quad(
                Quad::new(
                    Rect::new(r.x + inset, r.y, r.width - 2.0 * inset, r.height),
                    rgb(color),
                )
                .with_corner_radius(l.px(5.0)),
            );
        }
        if let Some(color) = row.color {
            // The pane's own colour, as its title bar or handle has it.
            let (width, gap) = (l.px(3.0), l.px(6.0));
            layer.background_quad(
                Quad::new(
                    Rect::new(r.x + inset, r.y + gap, width, r.height - 2.0 * gap),
                    rgb(color),
                )
                .with_corner_radius(width / 2.0),
            );
        }
        paint_row(
            layer,
            painter,
            &sessions.layout,
            i,
            row,
            &shades,
            &tones,
            glyphs,
        )?;
    }
    paint_scrollbar(layer, l, (view.total, view.rows.len(), view.first), &shades);
    if let Some(preview) = sessions.layout.preview {
        paint_preview(
            layer,
            painter,
            &sessions.layout,
            preview,
            view.preview,
            &shades,
            glyphs,
        )?;
    }
    Ok(())
}

/// The badges' colours, readable on the chosen row's band (so on the
/// others too).
struct Tones {
    red: Rgb,
    green: Rgb,
    yellow: Rgb,
}

impl Tones {
    fn new(c: &SessionColors, s: &Shades) -> Tones {
        Tones {
            red: contrast::ensure(c.red, s.selected, 3.0),
            green: contrast::ensure(c.green, s.selected, 3.0),
            yellow: contrast::ensure(c.yellow, s.selected, 3.0),
        }
    }
}

/// Row `i`: its two lines, each cut to leave room for its badges.
#[allow(clippy::too_many_arguments)] // The painter's usual state, and the row.
fn paint_row(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    layout: &SessionLayout,
    i: usize,
    row: &SessionRow<'_>,
    shades: &Shades,
    tones: &Tones,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let l = &layout.palette;
    let r = l.row(i);
    let percent = row.progress.map(|p| format!("{p}%"));
    let failed = row.failed.map(|code| format!("exit {code}"));
    let mut first: Vec<Badge<'_>> = Vec::with_capacity(4);
    if let Some(text) = &percent {
        first.push(Badge {
            text,
            marks: &[],
            color: shades.accent,
        });
    }
    match row.mark {
        Some(Mark::Bell) => first.push(Badge {
            text: "bell",
            marks: &[],
            color: tones.yellow,
        }),
        Some(Mark::Activity) => first.push(Badge {
            text: "activity",
            marks: &[],
            color: shades.text,
        }),
        Some(Mark::Watched) => first.push(Badge {
            text: "activity",
            marks: &[],
            color: shades.accent,
        }),
        None => {}
    }
    if row.current {
        first.push(Badge {
            text: "this pane",
            marks: &[],
            color: shades.dim,
        });
    }
    first.push(match (&failed, row.running) {
        (_, true) => Badge {
            text: "running",
            marks: &[],
            color: tones.green,
        },
        (Some(text), false) => Badge {
            text,
            marks: &[],
            color: tones.red,
        },
        (None, false) => Badge {
            text: "idle",
            marks: &[],
            color: shades.dim,
        },
    });
    let host = row
        .host
        .map(|(host, marks)| (format!("@{host}"), shift(marks, 1)));
    let mut second: Vec<Badge<'_>> = Vec::with_capacity(2);
    if let Some((text, marks)) = &host {
        second.push(Badge {
            text,
            marks,
            color: shades.dim,
        });
    }
    if let Some((text, marks)) = row.branch {
        second.push(Badge {
            text,
            marks,
            color: shades.dim,
        });
    }
    let top1 = (r.y + layout.first_line).round();
    let top2 = (r.y + layout.second_line).round();
    let cols1 = paint_badges(layer, painter, l, top1, &mut first, shades, glyphs)?;
    let cols2 = paint_badges(layer, painter, l, top2, &mut second, shades, glyphs)?;
    paint_line(
        layer,
        painter,
        (l.text_x, top1),
        (row.line1, row.line1_marks),
        cols1,
        (shades.text, shades.accent),
        glyphs,
    )?;
    // A long directory loses its start first: its end says most.
    let cut = cut_head(row.line2, row.line2_marks, row.cwd_chars, cols2);
    let line2 = cut
        .as_ref()
        .map_or((row.line2, row.line2_marks), |(t, m)| (t.as_str(), m));
    paint_line(
        layer,
        painter,
        (l.text_x, top2),
        line2,
        cols2,
        (shades.dim, shades.accent),
        glyphs,
    )
}

/// `text` cut to `cols` columns by dropping characters from the start of
/// its first `head` ones, `…` in their place, its `marks` moved along;
/// `None` when it fits, or when that would take all of them (the end of
/// the line is cut then).
fn cut_head(text: &str, marks: &[usize], head: usize, cols: usize) -> Option<(String, Vec<usize>)> {
    let width = cells(text);
    if width <= cols {
        return None;
    }
    // One column more for the "…".
    let over = width - cols + 1;
    if over >= head {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    out.push('…');
    out.extend(text.chars().skip(over));
    let marks = marks
        .iter()
        .filter(|&&m| m >= over)
        .map(|&m| m - over + 1)
        .collect();
    Some((out, marks))
}

/// Marks `by` characters later.
fn shift(marks: &[usize], by: usize) -> Vec<usize> {
    marks.iter().map(|m| m + by).collect()
}

/// Draw `badges` right to left from the right of the text, dropping the
/// first ones while they would leave the line fewer than
/// [`MIN_TEXT_COLS`] columns. Returns the columns left for the text.
fn paint_badges(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    l: &PaletteLayout,
    top: f32,
    badges: &mut Vec<Badge<'_>>,
    shades: &Shades,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<usize, AtlasReset> {
    let (cw, ch) = l.cell;
    let pad = l.px(4.0);
    let gap = l.px(4.0);
    let right = l.text_x + l.cols as f32 * cw;
    let width = |b: &Badge<'_>| cells(b.text) as f32 * cw + 2.0 * pad;
    let room = |badges: &[Badge<'_>]| {
        let used: f32 = badges.iter().map(|b| width(b) + gap).sum();
        ((right - l.text_x - used - cw) / cw).floor().max(0.0) as usize
    };
    while !badges.is_empty() && room(badges) < MIN_TEXT_COLS {
        badges.remove(0);
    }
    if badges.is_empty() {
        return Ok(l.cols);
    }
    let mut x = right;
    for badge in badges.iter().rev() {
        let w = width(badge);
        x -= w;
        let chip = Rect::new(x, top - l.px(1.0), w, ch + l.px(2.0));
        layer.background_quad(Quad::new(chip, rgb(shades.chip)).with_corner_radius(l.px(4.0)));
        paint_text(
            layer,
            painter,
            glyphs,
            (x + pad, top),
            badge.text,
            badge.marks,
            (badge.color, shades.accent),
        )?;
        x -= gap;
    }
    Ok(room(badges))
}

/// A line of a row cut to `cols` columns, its marked characters in
/// `colors.1`.
fn paint_line(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    origin: (f32, f32),
    (text, marks): (&str, &[usize]),
    cols: usize,
    colors: (Rgb, Rgb),
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let shown = head(text, cols);
    // A cut line ends in "…", which matched nothing.
    let kept = if shown.len() == text.len() {
        marks
    } else {
        let n = shown.chars().count().saturating_sub(1);
        &marks[..marks.partition_point(|&m| m < n)]
    };
    paint_text(layer, painter, glyphs, origin, &shown, kept, colors)
}

/// The box under the picker with the chosen pane's last lines, in the
/// terminal's text colour, a little dimmed.
fn paint_preview(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    layout: &SessionLayout,
    rect: Rect,
    lines: &[String],
    shades: &Shades,
    glyphs: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    let l = &layout.palette;
    let thickness = l.px(1.0).max(1.0);
    let preview = PaletteLayout { panel: rect, ..*l };
    paint_shadow(layer, &preview);
    layer.background_quad(
        Quad::new(rect, rgb(mix(shades.fill, shades.text, 0.02)))
            .with_border(thickness, rgb(shades.border))
            .with_corner_radius(l.radius),
    );
    let Some((x, y)) = layout.preview_text() else {
        return Ok(());
    };
    let ch = l.cell.1;
    if lines.is_empty() {
        return paint_text(
            layer,
            painter,
            glyphs,
            (x, y),
            &head("Nothing on the screen", l.cols),
            &[],
            (shades.dim, shades.dim),
        );
    }
    let color = mix(shades.fill, shades.text, 0.8);
    for (n, line) in lines
        .iter()
        .take(crate::sessions::PREVIEW_LINES)
        .enumerate()
    {
        paint_text(
            layer,
            painter,
            glyphs,
            (x, y + n as f32 * ch),
            &head(line, l.cols),
            &[],
            (color, color),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_directories_lose_their_start() {
        let line = "/var/lib/very/long/path · logs";
        // "/var", and "lo" of "logs".
        let marks = [0, 1, 26, 27];
        // Fits: as it is.
        assert_eq!(cut_head(line, &marks, 23, 40), None);
        // 10 columns too many: 11 characters go for the "…".
        let (text, kept) = cut_head(line, &marks, 23, 20).unwrap();
        assert_eq!(text, "…ry/long/path · logs");
        assert_eq!(kept, [16, 17]);
        let lo: String = kept.iter().map(|&m| text.chars().nth(m).unwrap()).collect();
        assert_eq!(lo, "lo");
        // Not even the directory's end fits: the line's end is cut.
        assert_eq!(cut_head(line, &marks, 23, 6), None);
        assert_eq!(cut_head(line, &marks, 0, 20), None);
    }
}
