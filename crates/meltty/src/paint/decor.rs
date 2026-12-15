//! Pane decorations around the cells: prompt marks in the left padding.

use meltty_config::Config;
use meltty_render::{Layer, Quad, Rect};
use meltty_term::RowFlags;

use super::cells::rgb;
use super::snapshot::PaneSnapshot;

/// How far the mark of a successful prompt is mixed from the text colour
/// towards the background: it should be seen, not stand out.
const MARK_FADE: f32 = 0.55;

/// Window-wide decoration settings of a frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecorParams {
    /// Mark prompts (OSC 133) in the left padding.
    pub prompt_marks: bool,
}

impl DecorParams {
    /// The settings `config` asks for.
    pub fn new(config: &Config) -> DecorParams {
        DecorParams {
            prompt_marks: config.terminal.prompt_marks,
        }
    }
}

/// Draw a short rounded bar in the left padding next to every prompt row
/// (red when the command run from it failed). `tile` is the pane's tile,
/// `origin` where its cells start: without room between them (a pane
/// that is not at the window's left edge) nothing is drawn.
pub fn paint_prompt_marks(
    layer: &mut Layer<'_>,
    snapshot: &PaneSnapshot,
    tile: Rect,
    origin: (f32, f32),
    cell_height: f32,
) {
    let gap = origin.0 - tile.x;
    if gap < 3.0 || cell_height < 4.0 {
        return;
    }
    let width = (gap / 4.0).round().clamp(1.0, 4.0);
    let x = tile.x + ((gap - width) / 2.0).round();
    let inset = (cell_height * 0.15).round();
    let colors = &snapshot.colors;
    let muted = colors.foreground.mix(colors.background, MARK_FADE);
    for (i, row) in snapshot.rows.iter().enumerate() {
        if !row.flags.contains(RowFlags::PROMPT) {
            continue;
        }
        let color = if row.flags.contains(RowFlags::FAILED) {
            colors.red
        } else {
            muted
        };
        let y = origin.1 + i as f32 * cell_height + inset;
        let rect = Rect::new(x, y, width, cell_height - 2.0 * inset);
        layer.background_quad(Quad::new(rect, rgb(color)).with_corner_radius(width / 2.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_render::Scene;
    use meltty_term::{TermConfig, TermSize, Terminal};

    fn snapshot(bytes: &[u8]) -> PaneSnapshot {
        let mut t = Terminal::new(TermSize::new(20, 4), TermConfig::default());
        t.advance(bytes);
        let mut s = PaneSnapshot::default();
        s.update(&t, 0);
        s
    }

    const TWO_COMMANDS: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07true\r\n\x1b]133;C\x07\
        \x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C\x07\x1b]133;D;1\x07";

    #[test]
    fn prompt_rows_get_a_mark_in_the_padding() {
        let s = snapshot(TWO_COMMANDS);
        let mut scene = Scene::new();
        let tile = Rect::new(0.0, 0.0, 200.0, 80.0);
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (12.0, 8.0), 20.0);
        assert_eq!(scene.quad_count(), 2, "one per prompt");

        let mut scene = Scene::new();
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (1.0, 8.0), 20.0);
        assert_eq!(scene.quad_count(), 0, "no room");
    }

    #[test]
    fn rows_without_prompts_get_none() {
        let s = snapshot(b"plain\r\ntext");
        let mut scene = Scene::new();
        let tile = Rect::new(0.0, 0.0, 200.0, 80.0);
        paint_prompt_marks(&mut scene.layer(None), &s, tile, (12.0, 8.0), 20.0);
        assert_eq!(scene.quad_count(), 0);
    }
}
