//! The settings window: every option of the config file as a page of
//! controls, written back to the file as they change. The TOML file stays
//! the only storage: the window reads it, edits it in place (keeping
//! comments and order) and applies what it wrote, like an edit made in an
//! editor.
//!
//! The window draws with meltty's own renderer and a small immediate-mode
//! widget layer (ADR 0006): [`view`] lays out and handles input,
//! [`widgets`] and [`draw`] paint, [`model`] holds the values and writes
//! the file, [`rows`] and [`keymap`] turn the schema and the keybindings
//! into rows, [`text_field`] edits text, [`window`] is the OS window and
//! [`snapshot`] renders the view headlessly (`meltty --settings-snapshot`).

pub mod draw;
pub mod keymap;
pub mod model;
pub mod rows;
pub mod snapshot;
pub mod text_field;
pub mod themes;
pub mod view;
pub mod widgets;
pub mod window;

use std::time::Instant;

use meltty_render::{AtlasReset, Renderer, Scene};

use draw::{Canvas, Palette, UiFont};
use view::SettingsView;

/// Lay out and draw a frame of `view` into `scene` (`width` × `height`
/// physical pixels), building it again when the glyph atlas was reset.
pub fn build_frame(
    view: &mut SettingsView,
    font: &mut UiFont,
    renderer: &mut Renderer,
    canvas: &mut Canvas,
    scene: &mut Scene,
    (width, height): (u32, u32),
    now: Instant,
) {
    // An atlas reset happens at most once per frame, so the second
    // attempt succeeds; the third is a safety net.
    for _ in 0..3 {
        match view.build(font, renderer, canvas, width, height, now) {
            Ok(()) => break,
            Err(AtlasReset) => log::debug!("settings: glyph atlas reset, building again"),
        }
    }
    let background = Palette::new(&view.model().config().colors).background;
    canvas.to_scene(scene, background, width, height);
    view.dirty = false;
}
