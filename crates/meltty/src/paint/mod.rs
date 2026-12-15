//! The painter: terminal snapshots + fonts → a render [`Scene`].
//!
//! A frame is built in two steps:
//!
//! 1. [`update_snapshot`] locks each visible pane's terminal just long
//!    enough to copy the rows that changed (see [`snapshot`]).
//! 2. [`Painter::build`] turns snapshots into the scene without any lock:
//!    one layer per pane (background, cached row instances, images), one
//!    layer on top of it for the cursor and IME preedit, layers for copy
//!    mode's cursor and an [`overlay`] such as the search bar, and the
//!    window's UI layer (dividers, dimming, tab bar hooks).
//!
//! When the glyph atlas fills up and is reset while building, every
//! cached instance is stale; the frame is simply built again.

pub mod cells;
pub mod cursor;
pub mod fonts;
pub mod highlight;
pub mod images;
pub mod overlay;
pub mod snapshot;
pub mod ui;

use std::time::{Duration, Instant};

use meltty_config::schema::UnfocusedCursor;
use meltty_render::{AtlasReset, ClipRect, Rect, Renderer, Scene};
use meltty_term::{Rgb, Terminal};
use parking_lot::FairMutex;

use crate::io::SYNC_TIMEOUT;
use cells::{CellPainter, GlyphInst, Scratch, emit_row, rgb};
use cursor::{CursorLook, Preedit, paint_cursor, paint_preedit};
use fonts::Fonts;
use highlight::Highlights;
use overlay::{CopyCursor, Overlay, paint_copy_cursor, paint_overlay};
use snapshot::PaneSnapshot;

/// A pane's painting state, kept between frames.
#[derive(Debug, Default)]
pub struct PaneRender {
    /// The copy of the visible rows, with cached instances.
    pub snapshot: PaneSnapshot,
    /// Identifies the terminal object; bump it when the terminal is
    /// replaced so nothing cached from the old one is reused.
    pub instance: u64,
    /// The selection, search matches and hovered link drawn over the text.
    pub highlights: Highlights,
    /// A box drawn over the pane, such as the search bar.
    pub overlay: Option<Overlay>,
    /// Copy mode's cursor.
    pub copy_cursor: Option<CopyCursor>,
}

/// Copy what changed in `term` into `render`'s snapshot. While an
/// application holds a synchronized update (mode 2026, at most
/// [`SYNC_TIMEOUT`]) the previous snapshot stays, so half-drawn updates
/// are never shown. Highlights (selection, search matches) are brought up
/// to date under the same lock. Returns whether anything changed.
pub fn update_snapshot(term: &FairMutex<Terminal>, render: &mut PaneRender) -> bool {
    let term = term.lock();
    if let Some(since) = term.synchronized_update_since()
        && since.elapsed() < SYNC_TIMEOUT
        && !render.snapshot.rows.is_empty()
    {
        return false;
    }
    render.highlights.refresh(&term);
    render
        .snapshot
        .update_with(&term, render.instance, &render.highlights)
}

/// One pane in a frame.
#[derive(Debug)]
pub struct PanePaint<'a> {
    /// The pane's painting state, with an up-to-date snapshot.
    pub render: &'a mut PaneRender,
    /// The pane's tile (padding included), physical pixels.
    pub tile: Rect,
    /// Where the cell grid starts, physical pixels.
    pub origin: (f32, f32),
    /// The pane has keyboard focus in a focused window.
    pub focused: bool,
    /// The pane is the focused pane of its tab (not dimmed).
    pub active: bool,
    /// Text being composed with an input method.
    pub preedit: Option<&'a Preedit>,
}

/// Window-wide settings of a frame.
#[derive(Debug, Clone, Copy)]
pub struct FrameParams<'a> {
    /// The window background (the configured default background).
    pub background: Rgb,
    /// Opacity of default backgrounds, 0–1.
    pub opacity: f32,
    /// Blink phase of blinking cursors.
    pub blink_on: bool,
    /// How unfocused cursors look.
    pub unfocused_cursor: UnfocusedCursor,
    /// How much inactive panes are dimmed, 0–1.
    pub dim_inactive: f32,
    /// Divider rectangles between split panes.
    pub dividers: &'a [Rect],
    /// Divider colour.
    pub divider_color: Rgb,
    /// Shape words for programming ligatures.
    pub ligatures: bool,
    /// While input is broadcast to every pane of the tab, the colour of the
    /// outline that marks them.
    pub broadcast: Option<Rgb>,
}

/// What building the last frame cost.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    /// Rows whose instances were rebuilt.
    pub rows_built: usize,
    /// Rows drawn.
    pub rows: usize,
    /// Builds started (more than one after an atlas reset).
    pub attempts: usize,
    /// CPU time spent building.
    pub build_time: Duration,
}

/// Builds the scene of one window. Keeps the scene and scratch buffers
/// between frames.
#[derive(Debug, Default)]
pub struct Painter {
    scene: Scene,
    scratch: Scratch,
    glyphs: Vec<GlyphInst>,
    stats: FrameStats,
}

impl Painter {
    /// A painter with empty buffers.
    pub fn new() -> Painter {
        Painter::default()
    }

    /// The scene built last.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// What the last build cost.
    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    /// Build the scene for `panes` (snapshots already updated).
    pub fn build(
        &mut self,
        renderer: &mut Renderer,
        fonts: &mut Fonts,
        panes: &mut [PanePaint<'_>],
        params: &FrameParams<'_>,
    ) -> &Scene {
        let start = Instant::now();
        self.stats = FrameStats::default();
        // An atlas reset happens at most once per frame, so the second
        // attempt succeeds; the third is a safety net.
        for _ in 0..3 {
            self.stats.attempts += 1;
            match self.try_build(renderer, fonts, panes, params) {
                Ok(()) => break,
                Err(AtlasReset) => {
                    log::debug!("glyph atlas reset, building the frame again");
                    self.stats.rows_built = 0;
                }
            }
        }
        self.stats.build_time = start.elapsed();
        &self.scene
    }

    fn try_build(
        &mut self,
        renderer: &mut Renderer,
        fonts: &mut Fonts,
        panes: &mut [PanePaint<'_>],
        params: &FrameParams<'_>,
    ) -> Result<(), AtlasReset> {
        let opacity = params.opacity.clamp(0.0, 1.0);
        self.scene
            .clear(rgb(params.background).with_opacity(opacity));
        let metrics = *fonts.metrics();
        let ch = metrics.cell_height as f32;
        let mut painter = CellPainter {
            fonts,
            renderer,
            ligatures: params.ligatures,
            scratch: &mut self.scratch,
        };
        for pane in panes.iter_mut() {
            let clip = Some(ClipRect::enclosing(pane.tile));
            let snapshot = &mut pane.render.snapshot;
            let (x, y) = pane.origin;
            {
                let mut layer = self.scene.layer(clip);
                if snapshot.colors.background != params.background {
                    layer.background(
                        pane.tile,
                        rgb(snapshot.colors.background).with_opacity(opacity),
                    );
                }
                for (i, row) in snapshot.rows.iter_mut().enumerate() {
                    if painter.update_row(row)? {
                        self.stats.rows_built += 1;
                    }
                    emit_row(&mut layer, &row.cache, x, y + i as f32 * ch, &metrics);
                }
                self.stats.rows += snapshot.rows.len();
                images::paint_images(&mut layer, painter.renderer, snapshot, (x, y));
            }
            let mut layer = self.scene.layer(clip);
            let look = CursorLook {
                focused: pane.focused,
                blink_on: params.blink_on,
                unfocused: params.unfocused_cursor,
            };
            paint_cursor(
                &mut layer,
                &mut painter,
                snapshot,
                (x, y),
                look,
                &mut self.glyphs,
            )?;
            if let Some(preedit) = pane.preedit {
                paint_preedit(
                    &mut layer,
                    &mut painter,
                    snapshot,
                    (x, y),
                    preedit,
                    &mut self.glyphs,
                )?;
            }
            if let Some(cursor) = &pane.render.copy_cursor {
                let mut layer = self.scene.layer(clip);
                paint_copy_cursor(
                    &mut layer,
                    &mut painter,
                    cursor,
                    &pane.render.snapshot,
                    (x, y),
                    pane.tile,
                    &pane.render.highlights.colors,
                    &mut self.glyphs,
                )?;
            }
            if let Some(overlay) = &pane.render.overlay {
                let mut layer = self.scene.layer(clip);
                paint_overlay(
                    &mut layer,
                    &mut painter,
                    overlay,
                    pane.tile,
                    &pane.render.snapshot.colors,
                    &pane.render.highlights.colors,
                    &mut self.glyphs,
                )?;
            }
        }
        let mut ui = self.scene.ui_layer();
        ui::paint_dividers(&mut ui, params.dividers, params.divider_color);
        let outline = metrics.box_thickness.max(1) as f32;
        for pane in panes.iter() {
            if !pane.active {
                ui::paint_dim(&mut ui, pane.tile, params.dim_inactive);
            }
            if let Some(color) = params.broadcast {
                ui::paint_outline(&mut ui, pane.tile, color, outline);
            }
            ui::paint_progress(&mut ui, pane.tile);
        }
        Ok(())
    }
}
