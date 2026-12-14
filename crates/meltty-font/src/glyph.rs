//! What the font system hands to the painter: references to glyphs and
//! their positions.

use crate::face::FaceId;

/// A glyph to draw, as resolved by the font system.
///
/// Cheap to copy and hash. Turn it into pixels with
/// [`FontSystem::rasterize`](crate::FontSystem::rasterize).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum GlyphRef {
    /// Glyph `id` of a loaded font face.
    Font {
        /// The face (including its synthetic bold/italic variant).
        face: FaceId,
        /// Glyph index in the face.
        id: u16,
    },
    /// A character drawn procedurally at exact cell size: box drawing,
    /// block elements, braille, legacy computing and powerline symbols.
    Builtin(char),
    /// No installed font has the character: drawn as a box.
    Tofu,
}

impl GlyphRef {
    /// The face of a font glyph.
    pub fn face(self) -> Option<FaceId> {
        match self {
            GlyphRef::Font { face, .. } => Some(face),
            _ => None,
        }
    }
}

/// A glyph positioned relative to the cell of the text it belongs to.
///
/// The painter draws a glyph at `cell origin + (x, -y)`, where the cell
/// origin is the left edge of the first cell of the glyph's cluster, at the
/// baseline (`cell top + CellMetrics::baseline`). All values are physical
/// pixels at the font system's size; multiply by the text scale for
/// scaled (kitty text sizing) text.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ShapedGlyph {
    /// The glyph.
    pub glyph: GlyphRef,
    /// Byte offset, in the shaped text, of the first character of the
    /// cluster this glyph belongs to. A ligature belongs to the cluster of
    /// its first character and may extend over the following cells.
    pub cluster: u32,
    /// Horizontal offset from the cluster origin (positive = right).
    pub x: f32,
    /// Vertical offset from the baseline (positive = up).
    pub y: f32,
    /// Advance width the font gives the glyph. Informational: the painter
    /// places glyphs on the cell grid, not by advances.
    pub advance: f32,
}

/// A shaped run, cheap to clone and shared with the font system's cache.
pub type ShapedRun = std::sync::Arc<[ShapedGlyph]>;
