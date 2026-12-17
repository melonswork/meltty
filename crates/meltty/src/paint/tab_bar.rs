//! Window chrome on the UI layer: the tab bar, the unified title row and
//! progress bars.
//!
//! The bar is a strip in `colors.tab_bar.background`; the active tab is
//! filled with `active_background` (the terminal background by default,
//! so it joins the panes), inactive tabs are separated by thin lines. A
//! tab a program coloured (OSC 6) is filled with its colour, faded while
//! it is not active. A dot before the title of a background tab marks
//! new output (in the title colour) or the bell (in the paused-progress
//! colour).
//! Titles are centred and ellipsized, drawn with the window's font on the
//! cell grid like terminal text. The shortcut that goes to a tab
//! (`tabs.show_shortcuts`) is dimmed at its right where there is room. A
//! tab's progress (OSC 9;4) is a thin bar under its title; without a tab
//! bar, a pane's progress is a thin bar along its top edge.
//!
//! Pane title bars (`panes.handles = "title_bars"`) are painted the
//! same way, one per pane, in the colours of the pane's state.
//!
//! A unified title row is painted like the bar, with its tabs or, without
//! them, the window title centred (on the active tab's colour, with its
//! progress under it, and the active tab's watch marks: a dot before it,
//! a ring after it); then "+", the menu button and the window buttons
//! meltty draws (on Linux) as thin strokes, on a round highlight while
//! the pointer is on them. The titles of an inactive window's row fade.

use meltty_render::{AtlasReset, Color, Layer, Quad, Rect};
use meltty_term::{Progress, Rgb};
use unicode_segmentation::UnicodeSegmentation;

use super::cells::{CellPainter, GlyphInst, rgb};
use super::ui::{WatchBadgePaint, paint_watch_badge};
use crate::layout;
use crate::tabs::bar::{self, BarLayout};
use crate::tabs::progress;
use crate::tabs::row::{RowButton, RowLayout};
use crate::tabs::title::{ellipsize, grapheme_cells, text_cells};
use crate::tabs::{ChromeColors, Mark, TabView};

/// Cells of title a tab must keep to show its shortcut too.
const MIN_TITLE_BESIDE_SHORTCUT: usize = 4;

/// How much a tab's shortcut fades into the tab.
const SHORTCUT_FADE: f32 = 0.5;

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

/// The unified title row of a frame.
#[derive(Debug, Clone, Copy)]
pub struct RowPaint<'a> {
    /// Where everything in it is.
    pub layout: &'a RowLayout,
    /// Every tab of the window, by index, when the row shows tabs.
    pub tabs: &'a [TabView<'a>],
    /// The window title, shown when the row has no tabs.
    pub title: &'a str,
    /// The active tab's colour: the row's, when it shows the title.
    pub color: Option<Rgb>,
    /// The active tab's progress, under the title.
    pub progress: Option<Progress>,
    /// The button under the pointer, highlighted.
    pub hover: Option<RowButton>,
    /// The button held down, highlighted more.
    pub pressed: Option<RowButton>,
    /// The window is not the active one: the titles fade.
    pub dim: bool,
    /// With the title: a pane of the active tab is watched
    /// (`watch_activity`, `watch_silence`), a ring after it.
    pub watched: bool,
    /// With the title: a watched pane of the active tab printed or fell
    /// silent and has not been looked at, a dot before it.
    pub alert: bool,
}

/// A progress bar on a pane, drawn when the tab bar is hidden.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneBar {
    /// The bar: along the pane's top edge, [`bar::progress_thickness`]
    /// high.
    pub rect: Rect,
    /// What it shows.
    pub progress: Progress,
}

/// A pane's title bar (`panes.handles = "title_bars"`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TitleBarPaint<'a> {
    /// What is painted: the bar, out over the window padding it touches.
    pub rect: Rect,
    /// The bar as laid out: the title is centred in it.
    pub bar: Rect,
    /// The title.
    pub title: &'a str,
    /// The bar's colour.
    pub background: Rgb,
    /// The title's colour.
    pub foreground: Rgb,
    /// The bell rang in the pane since it last had the focus, or it is
    /// watched and printed since it was last looked at: a dot of this
    /// colour before the title.
    pub bell: Option<Rgb>,
    /// It is watched (`watch_activity`, `watch_silence`): a ring after
    /// the title.
    pub watched: bool,
}

/// The window chrome of a frame.
#[derive(Debug, Clone, Copy)]
pub struct ChromePaint<'a> {
    /// The unified title row, when there is one.
    pub row: Option<RowPaint<'a>>,
    /// The tab bar, when it is shown.
    pub tab_bar: Option<TabBarPaint<'a>>,
    /// Progress bars on panes.
    pub pane_bars: &'a [PaneBar],
    /// The marks in the corners of watched panes without title bars.
    pub badges: &'a [WatchBadgePaint],
    /// Its colours.
    pub colors: ChromeColors,
    /// Where indeterminate progress is in its animation, 0 to 1 (see
    /// [`progress::phase`]).
    pub phase: f32,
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
    if let Some(row) = &chrome.row {
        paint_row(layer, painter, row, chrome, scratch)?;
    }
    if let Some(bar) = &chrome.tab_bar {
        if let Some(above) = bar.above {
            layer.background(above, rgb(chrome.colors.background));
        }
        let rect = layout::rect(bar.layout.rect);
        layer.background(rect, rgb(chrome.colors.background));
        paint_tabs(
            layer,
            painter,
            bar.layout,
            bar.tabs,
            &chrome.colors,
            chrome,
            scratch,
        )?;
    }
    for pane in chrome.pane_bars {
        paint_progress(layer, pane.rect, pane.progress, chrome, None);
    }
    for badge in chrome.badges {
        paint_watch_badge(layer, badge);
    }
    Ok(())
}

/// A progress bar in `rect`: the filled part in the state's colour, over a
/// faint track (`colors.background` mixed in, or `track` when given) when
/// the fill is part of something.
fn paint_progress(
    layer: &mut Layer<'_>,
    rect: Rect,
    progress: Progress,
    chrome: &ChromePaint<'_>,
    track: Option<Rgb>,
) {
    let color = progress::color(progress.state, &chrome.colors);
    let radius = (rect.height / 2.0).floor();
    if progress::has_track(progress) {
        let track = track.unwrap_or_else(|| color.mix(chrome.colors.background, 0.75));
        layer.overlay_quad(Quad::new(rect, rgb(track)).with_corner_radius(radius));
    }
    let (start, end) = progress::fill(progress, chrome.phase);
    let x0 = (rect.x + start * rect.width).round();
    let x1 = (rect.x + end * rect.width).round();
    if x1 > x0 {
        let fill = Rect::new(x0, rect.y, x1 - x0, rect.height);
        layer.overlay_quad(Quad::new(fill, rgb(color)).with_corner_radius(radius));
    }
}

/// Draw the tabs of a bar (or a row) in `colors`, over its background.
fn paint_tabs(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    bar: &BarLayout,
    tabs: &[TabView<'_>],
    colors: &ChromeColors,
    chrome: &ChromePaint<'_>,
    scratch: &mut Scratch,
) -> Result<(), AtlasReset> {
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width as f32, m.cell_height as f32);
    let line = m.box_thickness.max(1) as f32;
    let thickness = bar::progress_thickness(m.cell_height) as f32;
    let separator = colors.foreground.mix(colors.background, 0.7);
    // The tabs share their room by cells: the narrowest sets it for all,
    // so a pixel more does not give one a cell more than its neighbour.
    let narrowest = bar.tabs.iter().map(|r| r.width).min().unwrap_or(0) as f32;
    let room = ((narrowest - 2.0 * cw) / cw).floor().max(0.0) as usize;
    let last = bar.first + bar.tabs.len().saturating_sub(1);
    for (index, rect) in bar.shown() {
        let Some(tab) = tabs.get(index) else {
            continue;
        };
        let rect = layout::rect(rect);
        let (background, foreground) = colors.tab(tab.active, tab.color);
        if background != colors.background {
            layer.background(rect, rgb(background));
        }
        let plain = |t: &TabView<'_>| !t.active && t.color.is_none();
        let after_plain = index > bar.first && tabs.get(index - 1).is_some_and(plain);
        if plain(tab) && after_plain {
            let height = (rect.height / 2.0).round();
            let y = rect.y + ((rect.height - height) / 2.0).round();
            layer.background(Rect::new(rect.x, y, line, height), rgb(separator));
        }
        // The shortcut, where it leaves room for some of the title.
        let shortcut = tab
            .shortcut
            .map(|label| (label, text_cells(label)))
            .filter(|&(_, cells)| room >= cells + 1 + MIN_TITLE_BESIDE_SHORTCUT);
        let title_room = shortcut.map_or(room, |(_, cells)| room - cells - 1);
        // A watched tab keeps two cells for its ring after the title.
        let ring = tab.watched && title_room > 2;
        let title_room = if ring { title_room - 2 } else { title_room };
        let cells = ellipsize(tab.title, title_room, &mut scratch.title);
        let mut x = (rect.x + (rect.width - cells as f32 * cw) / 2.0).round();
        let y = (rect.y + (rect.height - ch) / 2.0).round();
        if let Some((label, label_cells)) = shortcut {
            let label_x = (rect.x + rect.width - (label_cells as f32 + 1.0) * cw).round();
            // Centred unless that would run into the shortcut.
            x = x.min(label_x - cw - cells as f32 * cw).max(rect.x + cw);
            let dim = foreground.mix(background, SHORTCUT_FADE);
            title_glyphs(painter, label, dim, &mut scratch.glyphs)?;
            for g in &scratch.glyphs {
                layer.glyph(label_x + g.x, y + g.y, g.glyph, g.color);
            }
        }
        title_glyphs(painter, &scratch.title, foreground, &mut scratch.glyphs)?;
        for g in &scratch.glyphs {
            layer.glyph(x + g.x, y + g.y, g.glyph, g.color);
        }
        if ring {
            paint_ring(
                layer,
                x + cells as f32 * cw + 0.75 * cw,
                rect,
                ch,
                foreground,
            );
        }
        // Tabs left out beyond either end: an arrow in the padding.
        let arrow_y = (rect.y + (rect.height - ch) / 2.0).round();
        for (hidden, mark, arrow_x) in [
            (index == bar.first && bar.hidden_before() > 0, "«", rect.x),
            (
                index == last && bar.hidden_after() > 0,
                "»",
                rect.x + rect.width - cw,
            ),
        ] {
            if hidden && rect.width > 4.0 * cw {
                title_glyphs(painter, mark, foreground, &mut scratch.glyphs)?;
                for g in &scratch.glyphs {
                    layer.glyph(arrow_x.round() + g.x, arrow_y + g.y, g.glyph, g.color);
                }
            }
        }
        // Marks are for tabs not looked at, but a watched pane's stays
        // until it is.
        if let Some(mark) = tab.mark.filter(|m| !tab.active || *m == Mark::Watched) {
            // A dot in the padding before the title.
            let color = match mark {
                Mark::Activity => foreground,
                Mark::Bell => colors.paused,
                Mark::Watched => colors.normal,
            };
            paint_dot(
                layer,
                x - 0.75 * cw,
                rect,
                (ch * 0.25).round().max(4.0),
                color,
            );
        }
        if let Some(progress) = tab.progress {
            // Under the title, as wide as the room for it.
            let inset = if rect.width > 4.0 * cw { cw } else { 0.0 };
            let bar = Rect::new(
                rect.x + inset,
                rect.y + rect.height - 2.0 * thickness,
                rect.width - 2.0 * inset,
                thickness,
            );
            let track = progress::color(progress.state, colors).mix(background, 0.75);
            paint_progress(layer, bar, progress, chrome, Some(track));
        }
    }
    Ok(())
}

/// Draw a unified title row.
fn paint_row(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    row: &RowPaint<'_>,
    chrome: &ChromePaint<'_>,
    scratch: &mut Scratch,
) -> Result<(), AtlasReset> {
    let colors = if row.dim {
        chrome.colors.dimmed()
    } else {
        chrome.colors
    };
    let rect = layout::rect(row.layout.rect);
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width as f32, m.cell_height as f32);
    let showing_tabs = row.layout.tabs.as_ref();
    // The title on the active tab's colour, as one tab would show it.
    let (background, foreground) = match (showing_tabs, row.color) {
        (None, Some(color)) => colors.tab(true, Some(color)),
        _ => (colors.background, colors.active_foreground),
    };
    layer.background(rect, rgb(background));
    if let Some(tabs) = showing_tabs {
        paint_tabs(layer, painter, tabs, row.tabs, &colors, chrome, scratch)?;
    } else {
        let room = layout::rect(row.layout.title);
        let cells = ((room.width - 2.0 * cw) / cw).floor().max(0.0) as usize;
        // A watched tab keeps two cells for its ring after the title.
        let ring = row.watched && cells > 2;
        let cells = ellipsize(
            row.title,
            if ring { cells - 2 } else { cells },
            &mut scratch.title,
        );
        // Centred with its ring.
        let marked = if ring { cells + 2 } else { cells };
        let x = row.layout.title_x(marked as u32, m.cell_width) as f32;
        let y = (rect.y + (rect.height - ch) / 2.0).round();
        title_glyphs(painter, &scratch.title, foreground, &mut scratch.glyphs)?;
        for g in &scratch.glyphs {
            layer.glyph(x + g.x, y + g.y, g.glyph, g.color);
        }
        if ring {
            paint_ring(
                layer,
                x + cells as f32 * cw + 0.75 * cw,
                rect,
                ch,
                foreground,
            );
        }
        if row.alert {
            paint_dot(
                layer,
                x - 0.75 * cw,
                rect,
                (ch * 0.25).round().max(4.0),
                colors.normal,
            );
        }
        if let Some(progress) = row.progress {
            // Under the title, a little wider than it.
            let thickness = bar::progress_thickness(m.cell_height) as f32;
            let width = (cells.max(12) as f32 * cw).min(room.width);
            let centre = x + cells as f32 * cw / 2.0;
            let left = (centre - width / 2.0).clamp(room.x, room.x + room.width - width);
            let bar = Rect::new(
                left.round(),
                rect.y + rect.height - 2.0 * thickness,
                width.round(),
                thickness,
            );
            let track = progress::color(progress.state, &colors).mix(background, 0.75);
            paint_progress(layer, bar, progress, chrome, Some(track));
        }
    }
    // The buttons in the inactive titles' colour, or on a tab colour in
    // the title's, which reads on it.
    let ink = if background == colors.background {
        colors.foreground.mix(background, 0.1)
    } else {
        foreground
    };
    for button in [
        RowButton::NewTab,
        RowButton::Menu,
        RowButton::Minimize,
        RowButton::Maximize,
        RowButton::Close,
    ] {
        let Some(area) = row.layout.button(button) else {
            continue;
        };
        let area = layout::rect(area);
        // A square in the middle of the button, a line high and wide.
        let side = (ch * 1.25).round().min(area.width).min(area.height);
        let square = Rect::new(
            (area.x + (area.width - side) / 2.0).round(),
            (area.y + (area.height - side) / 2.0).round(),
            side,
            side,
        );
        let highlight = if row.pressed == Some(button) {
            Some(0.7)
        } else if row.hover == Some(button) {
            Some(0.85)
        } else {
            None
        };
        if let Some(fade) = highlight {
            let fill = colors.foreground.mix(background, fade);
            layer.overlay_quad(Quad::new(square, rgb(fill)).with_corner_radius(side / 2.0));
        }
        paint_button_icon(layer, button, square, ink, m.cell_height);
    }
    Ok(())
}

/// The icon of a row button in the middle of `square`: thin strokes
/// about half as wide as it.
fn paint_button_icon(layer: &mut Layer<'_>, button: RowButton, square: Rect, ink: Rgb, ch: u32) {
    let stroke = (ch as f32 / 14.0).round().max(1.0);
    let size = (square.width * 0.5 / 2.0).round() * 2.0;
    let x = (square.x + (square.width - size) / 2.0).round();
    let y = (square.y + (square.height - size) / 2.0).round();
    let mid = |start: f32| (start + (size - stroke) / 2.0).round();
    let color = rgb(ink);
    match button {
        RowButton::NewTab => {
            layer.overlay(Rect::new(x, mid(y), size, stroke), color);
            layer.overlay(Rect::new(mid(x), y, stroke, size), color);
        }
        RowButton::Menu => {
            // Three lines, the middle one in the middle.
            let gap = ((size - stroke) / 2.0).round().min(stroke * 4.0);
            for dy in [-gap, 0.0, gap] {
                layer.overlay(Rect::new(x, mid(y) + dy, size, stroke), color);
            }
        }
        RowButton::Minimize => {
            layer.overlay(Rect::new(x, mid(y), size, stroke), color);
        }
        RowButton::Maximize => {
            let outline = Rect::new(x, y, size, size);
            layer.overlay_quad(Quad::new(outline, Color::TRANSPARENT).with_border(stroke, color));
        }
        RowButton::Close => {
            // Two diagonals of round dots, a pixel apart: a smooth line.
            let dot = stroke + 0.5;
            let steps = (size - dot).max(1.0) as u32;
            for i in 0..=steps {
                let t = i as f32;
                for dx in [t, size - dot - t] {
                    let point = Rect::new(x + dx, y + t, dot, dot);
                    layer.overlay_quad(Quad::new(point, color).with_corner_radius(dot / 2.0));
                }
            }
        }
    }
}

/// A dot `size` across centred at `x` in `rect` (a tab, a title bar or
/// the title row), kept inside it: a mark before a title.
fn paint_dot(layer: &mut Layer<'_>, x: f32, rect: Rect, size: f32, color: Rgb) {
    let dot = Rect::new(
        (x - size / 2.0).round().max(rect.x + 1.0),
        (rect.y + (rect.height - size) / 2.0).round(),
        size,
        size,
    );
    layer.overlay_quad(Quad::new(dot, rgb(color)).with_corner_radius(size / 2.0));
}

/// A small ring centred at `x` in `rect` (a tab or a title bar), in
/// `color`: the pane is watched (`watch_activity`, `watch_silence`).
fn paint_ring(layer: &mut Layer<'_>, x: f32, rect: Rect, ch: f32, color: Rgb) {
    let size = (ch * 0.35).round().max(5.0);
    let ring = Rect::new(
        (x - size / 2.0).round(),
        (rect.y + (rect.height - size) / 2.0).round(),
        size,
        size,
    );
    if ring.right() > rect.right() {
        return;
    }
    let width = (size / 5.0).round().max(1.0);
    let quad = Quad::new(ring, Color::TRANSPARENT);
    layer.overlay_quad(
        quad.with_corner_radius(size / 2.0)
            .with_border(width, rgb(color)),
    );
}

/// Draw pane title bars: each title centred and ellipsized on its bar,
/// with a dot before it when the bell rang or a watched pane printed,
/// and a ring after it while the pane is watched.
pub fn paint_title_bars(
    layer: &mut Layer<'_>,
    painter: &mut CellPainter<'_>,
    bars: &[TitleBarPaint<'_>],
    scratch: &mut Scratch,
) -> Result<(), AtlasReset> {
    let m = painter.metrics();
    let (cw, ch) = (m.cell_width as f32, m.cell_height as f32);
    for bar in bars {
        layer.background(bar.rect, rgb(bar.background));
        let room = ((bar.bar.width - 2.0 * cw) / cw).floor().max(0.0) as usize;
        let ring = bar.watched && room > 2;
        let room = if ring { room - 2 } else { room };
        let cells = ellipsize(bar.title, room, &mut scratch.title);
        let x = (bar.bar.x + (bar.bar.width - cells as f32 * cw) / 2.0).round();
        let y = (bar.bar.y + (bar.bar.height - ch) / 2.0).round();
        title_glyphs(painter, &scratch.title, bar.foreground, &mut scratch.glyphs)?;
        for g in &scratch.glyphs {
            layer.glyph(x + g.x, y + g.y, g.glyph, g.color);
        }
        if ring {
            paint_ring(
                layer,
                x + cells as f32 * cw + 0.75 * cw,
                bar.bar,
                ch,
                bar.foreground,
            );
        }
        if let Some(color) = bar.bell {
            paint_dot(
                layer,
                x - 0.75 * cw,
                bar.bar,
                (ch * 0.3).round().max(4.0),
                color,
            );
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
