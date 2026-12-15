//! Window chrome on the UI layer: the tab bar.
//!
//! The bar is a strip in `colors.tab_bar.background`; the active tab is
//! filled with `active_background` (the terminal background by default,
//! so it joins the panes), inactive tabs are separated by thin lines.
//! Titles are centred and ellipsized, drawn with the window's font on the
//! cell grid like terminal text.

use meltty_render::{AtlasReset, Layer, Rect};
use meltty_term::Rgb;
use unicode_segmentation::UnicodeSegmentation;

use super::cells::{CellPainter, GlyphInst, rgb};
use crate::layout;
use crate::tabs::bar::BarLayout;
use crate::tabs::title::{ellipsize, grapheme_cells};
use crate::tabs::{ChromeColors, TabView};

/// The tab bar of a frame.
#[derive(Debug, Clone, Copy)]
pub struct TabBarPaint<'a> {
    /// Where the tabs are.
    pub layout: &'a BarLayout,
    /// Every tab of the window, by index (only those shown are drawn).
    pub tabs: &'a [TabView<'a>],
    /// A strip to paint in the bar's colour too: what is above a bar at
    /// the top, under a transparent title bar.
    pub above: Option<Rect>,
}

/// The window chrome of a frame.
#[derive(Debug, Clone, Copy)]
pub struct ChromePaint<'a> {
    /// The tab bar, when it is shown.
    pub tab_bar: Option<TabBarPaint<'a>>,
    /// Its colours.
    pub colors: ChromeColors,
}

/// Buffers reused between frames.
#[derive(Debug, Default)]
pub struct Scratch {
    title: String,
    glyphs: Vec<GlyphInst>,
}

/// Draw the window chrome.
pub fn paint_chrome(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    chrome: &ChromePaint<'_>,
    scratch: &mut Scratch,
) -> Result<(), AtlasReset> {
    if let Some(bar) = &chrome.tab_bar {
        paint_tab_bar(layer, painter, bar, &chrome.colors, scratch)?;
    }
    Ok(())
}

/// Draw the tab bar.
fn paint_tab_bar(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    bar: &TabBarPaint<'_>,
    colors: &ChromeColors,
    scratch: &mut Scratch,
) -> Result<(), AtlasReset> {
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width as f32, m.cell_height as f32);
    let line = m.box_thickness.max(1) as f32;
    if let Some(above) = bar.above {
        layer.background(above, rgb(colors.background));
    }
    layer.background(layout::rect(bar.layout.rect), rgb(colors.background));
    let separator = colors.foreground.mix(colors.background, 0.7);
    for (index, rect) in bar.layout.shown() {
        let Some(tab) = bar.tabs.get(index) else {
            continue;
        };
        let rect = layout::rect(rect);
        let (background, foreground) = if tab.active {
            (colors.active_background, colors.active_foreground)
        } else {
            (colors.background, colors.foreground)
        };
        if background != colors.background {
            layer.background(rect, rgb(background));
        }
        let after_inactive =
            index > bar.layout.first && bar.tabs.get(index - 1).is_some_and(|t| !t.active);
        if !tab.active && after_inactive {
            let height = (rect.height / 2.0).round();
            let y = rect.y + ((rect.height - height) / 2.0).round();
            layer.background(Rect::new(rect.x, y, line, height), rgb(separator));
        }
        let room = ((rect.width - 2.0 * cw) / cw).floor().max(0.0) as usize;
        let cells = ellipsize(tab.title, room, &mut scratch.title);
        let x = (rect.x + (rect.width - cells as f32 * cw) / 2.0).round();
        let y = (rect.y + (rect.height - ch) / 2.0).round();
        title_glyphs(painter, &scratch.title, foreground, &mut scratch.glyphs)?;
        for g in &scratch.glyphs {
            layer.glyph(x + g.x, y + g.y, g.glyph, g.color);
        }
    }
    Ok(())
}

/// The glyphs of `title` on consecutive cells from column 0.
fn title_glyphs(
    painter: &mut CellPainter<'_>,
    title: &str,
    color: Rgb,
    out: &mut Vec<GlyphInst>,
) -> Result<(), AtlasReset> {
    out.clear();
    let mut col = 0;
    for grapheme in title.graphemes(true) {
        let width = grapheme_cells(grapheme);
        if grapheme != " " {
            painter.cluster_glyphs(grapheme, col, width as u8, color, out)?;
        }
        col += width;
    }
    Ok(())
}
