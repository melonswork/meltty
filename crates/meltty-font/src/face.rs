//! Loaded font faces: memory-mapped font data plus what the rest of the
//! crate needs to know about a face (metrics, colour, synthesis).

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use swash::proxy::{CharmapProxy, MetricsProxy};
use swash::{CacheKey, FontRef, tag_from_bytes};

use crate::discovery::FaceDescriptor;

/// A face loaded by a [`FontSystem`](crate::FontSystem): a font file face
/// plus its synthetic bold/italic variant. Ids are never reused while the
/// font system lives, also across [`reconfigure`](crate::FontSystem::reconfigure).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(pub(crate) u16);

impl FaceId {
    /// The id as a dense index (0, 1, 2, …), e.g. for packing cache keys.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// The bytes of a font file, memory mapped: font files can be huge (Apple
/// Color Emoji is 180 MB) and only a few pages of them are ever touched.
pub(crate) type FontData = memmap2::Mmap;

/// Memory maps shared by all faces of a file.
#[derive(Default)]
pub(crate) struct DataCache {
    files: HashMap<PathBuf, Option<Arc<FontData>>>,
}

impl DataCache {
    /// The data of a font file, mapped on first use. Failures are cached
    /// too, so a broken file is only tried once.
    pub fn get(&mut self, path: &Path) -> Option<Arc<FontData>> {
        if let Some(entry) = self.files.get(path) {
            return entry.clone();
        }
        let data = map_file(path);
        if data.is_none() {
            log::warn!("font: cannot open {}", path.display());
        }
        self.files.insert(path.to_owned(), data.clone());
        data
    }
}

fn map_file(path: &Path) -> Option<Arc<FontData>> {
    let file = File::open(path).ok()?;
    // SAFETY: the file is mapped read-only and never written through. If
    // another process truncates or rewrites the file while it is mapped,
    // reads may observe the new bytes or fault; every mmap-based font stack
    // (fontdb, FreeType, CoreText) accepts this, as font files are not
    // modified in place in practice. All parsing of the bytes is bounds
    // checked, so changed contents cannot cause memory unsafety.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(Arc::new(map))
}

/// Vertical metrics of a face in font units.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub(crate) struct FaceMetrics {
    pub units_per_em: f32,
    pub ascent: f32,
    /// Positive distance below the baseline.
    pub descent: f32,
    pub leading: f32,
    pub x_height: f32,
    pub cap_height: f32,
    /// Top of the underline relative to the baseline (negative = below).
    pub underline_position: f32,
    pub underline_thickness: f32,
    /// Top of the strikeout stroke relative to the baseline.
    pub strikeout_position: f32,
    pub strikeout_thickness: f32,
}

/// A face ready for shaping and rasterization.
pub(crate) struct Face {
    data: Arc<FontData>,
    offset: u32,
    key: CacheKey,
    charmap: CharmapProxy,
    glyph_metrics: MetricsProxy,
    /// File, index and names of the face.
    pub desc: FaceDescriptor,
    /// Normalized variation coordinates (e.g. `wght` for bold from a
    /// variable font). Empty for the default instance.
    pub coords: Vec<i16>,
    pub synthetic_bold: bool,
    pub synthetic_italic: bool,
    /// The face has colour glyphs (COLR, sbix or CBDT tables).
    pub color: bool,
    /// The face's COLR table has COLRv1 paint graphs, which swash does
    /// not draw (see [`crate::colr`]).
    pub colr_v1: bool,
    pub metrics: FaceMetrics,
    /// Glyph of U+0020, which never has ink.
    pub space_glyph: u16,
}

/// Synthesis and variation applied on top of a face's file data.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Variant {
    pub coords: Vec<i16>,
    pub synthetic_bold: bool,
    pub synthetic_italic: bool,
}

const GLYF: u32 = tag_from_bytes(b"glyf");
const CFF: u32 = tag_from_bytes(b"CFF ");
const CFF2: u32 = tag_from_bytes(b"CFF2");
const EBDT: u32 = tag_from_bytes(b"EBDT");
const COLR: u32 = tag_from_bytes(b"COLR");
const CPAL: u32 = tag_from_bytes(b"CPAL");
const SBIX: u32 = tag_from_bytes(b"sbix");
const CBDT: u32 = tag_from_bytes(b"CBDT");
const OS2: u32 = tag_from_bytes(b"OS/2");

/// Whether swash can draw the glyphs of `font`: it has outlines (glyf,
/// CFF, CFF2) or embedded bitmaps (sbix, CBDT, EBDT). Apple's `hvgl`
/// format (PingFang on macOS 26) is not supported.
pub(crate) fn is_drawable(font: &FontRef<'_>) -> bool {
    [GLYF, CFF, CFF2, SBIX, CBDT, EBDT]
        .iter()
        .any(|&tag| font.table(tag).is_some())
}

impl Face {
    /// Parses face `index` of `data`. Returns `None` for data that is not a
    /// usable font.
    pub fn new(data: Arc<FontData>, desc: FaceDescriptor, variant: Variant) -> Option<Face> {
        let font = FontRef::from_index(&data, desc.index as usize)?;
        if !is_drawable(&font) {
            log::debug!(
                "font: {} has no glyph format we can draw, skipping",
                desc.postscript_name
            );
            return None;
        }
        let (offset, key) = (font.offset, font.key);
        let color = (font.table(COLR).is_some() && font.table(CPAL).is_some())
            || font.table(SBIX).is_some()
            || font.table(CBDT).is_some();
        let colr_v1 = color && font.table(COLR).is_some_and(crate::colr::is_v1_table);
        let metrics = read_metrics(&font, &variant.coords)?;
        let charmap = CharmapProxy::from_font(&font);
        let space_glyph = charmap.materialize(&font).map(' ');
        let glyph_metrics = MetricsProxy::from_font(&font);
        Some(Face {
            data,
            offset,
            key,
            charmap,
            glyph_metrics,
            space_glyph,
            desc,
            coords: variant.coords,
            synthetic_bold: variant.synthetic_bold,
            synthetic_italic: variant.synthetic_italic,
            color,
            colr_v1,
            metrics,
        })
    }

    /// The bytes of the font file.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The swash view of this face.
    pub fn font(&self) -> FontRef<'_> {
        FontRef {
            data: &self.data,
            offset: self.offset,
            key: self.key,
        }
    }

    /// The glyph for a character, 0 if the face lacks it.
    pub fn glyph_id(&self, ch: char) -> u16 {
        self.charmap().map(ch)
    }

    /// The character map, for repeated lookups.
    pub fn charmap(&self) -> swash::Charmap<'_> {
        self.charmap.materialize(&self.font())
    }

    /// Advance width of a glyph in font units.
    pub fn advance(&self, glyph_id: u16) -> f32 {
        self.glyph_metrics
            .materialize_glyph_metrics(&self.font(), &self.coords)
            .advance_width(glyph_id)
    }

    /// Whether the face can be used for emoji presentation.
    pub fn is_emoji(&self) -> bool {
        self.color
    }

    /// Normalized coordinates that move a variable font to `value` on the
    /// `axis` (e.g. `wght` 700), or `None` if the face has no such axis.
    pub fn axis_coords(data: &[u8], index: u32, axis: &[u8; 4], value: f32) -> Option<Vec<i16>> {
        let font = FontRef::from_index(data, index as usize)?;
        let variations = font.variations();
        let var = variations.find_by_tag(tag_from_bytes(axis))?;
        let value = value.clamp(var.min_value(), var.max_value());
        if value == var.default_value() {
            return None;
        }
        let mut coords = vec![0i16; variations.len()];
        *coords.get_mut(var.index())? = var.normalize(value);
        Some(coords)
    }

    /// Human-readable identification for logs.
    pub fn describe(&self) -> String {
        let mut s = format!("{} ({}", self.desc.family, self.desc.path.display());
        if self.desc.index != 0 {
            s.push_str(&format!("#{}", self.desc.index));
        }
        s.push(')');
        if !self.coords.is_empty() {
            s.push_str(" variable");
        }
        if self.color {
            s.push_str(" color");
        }
        if self.synthetic_bold {
            s.push_str(" +synthetic bold");
        }
        if self.synthetic_italic {
            s.push_str(" +synthetic italic");
        }
        s
    }
}

fn read_metrics(font: &FontRef<'_>, coords: &[i16]) -> Option<FaceMetrics> {
    let m = font.metrics(coords);
    if m.units_per_em == 0 {
        return None;
    }
    // swash folds the OS/2 strikeout size into `stroke_size`, then
    // overwrites it with the underline thickness; read it directly.
    let strikeout_thickness = font
        .table(OS2)
        .and_then(|os2| os2.get(26..28))
        .map(|b| i16::from_be_bytes([b[0], b[1]]) as f32)
        .unwrap_or(0.0);
    Some(FaceMetrics {
        units_per_em: m.units_per_em as f32,
        ascent: m.ascent,
        descent: m.descent,
        leading: m.leading.max(0.0),
        x_height: m.x_height,
        cap_height: m.cap_height,
        underline_position: m.underline_offset,
        underline_thickness: m.stroke_size,
        strikeout_position: m.strikeout_offset,
        strikeout_thickness,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawable(path: &str) -> Option<bool> {
        let data = map_file(Path::new(path))?;
        let font = FontRef::from_index(&data, 0)?;
        Some(is_drawable(&font))
    }

    #[test]
    fn hvgl_faces_are_not_drawable() {
        // PingFang on macOS 26 has only `hvgl` outlines.
        let pingfang = "/System/Library/PrivateFrameworks/FontServices.framework/\
                        Versions/A/Resources/Reserved/PingFangUI.ttc";
        match drawable(pingfang) {
            Some(drawable) => {
                let data = map_file(Path::new(pingfang)).unwrap();
                let hvgl = FontRef::from_index(&data, 0)
                    .and_then(|f| f.table(tag_from_bytes(b"hvgl")))
                    .is_some();
                assert_eq!(drawable, !hvgl);
            }
            None => eprintln!("skipping: PingFangUI.ttc not present"),
        }
        let some = crate::discovery::tests::some_small_font().map(|p| p.display().to_string());
        if let Some(path) = some {
            assert_eq!(drawable(&path), Some(true), "{path}");
        }
    }
}
