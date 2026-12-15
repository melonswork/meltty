//! A window's font system and its link to the shared glyph atlas.
//!
//! Every window has its own [`FontSystem`] (scale factor and font zoom are
//! per window) while all windows share one renderer and so one glyph
//! atlas. Glyph keys of different font systems are unrelated, so each
//! [`Fonts`] salts its keys: within one font system the mapping is a
//! bijection (no collisions at all), across font systems collisions are
//! as unlikely as random 64-bit values colliding.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use meltty_font::{
    BitmapKind, CellMetrics, Decoration, FontError, FontIndex, FontSpec, FontSystem, GlyphRef,
};
use meltty_render::{AtlasGlyph, AtlasReset, GlyphBitmap, GlyphFormat, Renderer};

/// A font system plus what the painter needs to cache its output.
pub struct Fonts {
    system: FontSystem,
    salt: u64,
    generation: u64,
    metrics: CellMetrics,
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fonts")
            .field("system", &self.system)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Fonts {
    /// Fonts for `spec` at `scale_factor`, sharing `index` if given (the
    /// first window loads it).
    pub fn new(
        index: Option<Arc<FontIndex>>,
        spec: &FontSpec,
        scale_factor: f32,
    ) -> Result<Fonts, FontError> {
        let system = match index {
            Some(index) => FontSystem::with_index(index, spec, scale_factor)?,
            None => FontSystem::new(spec, scale_factor)?,
        };
        static NEXT_SALT: AtomicU64 = AtomicU64::new(0);
        let salt = NEXT_SALT
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let metrics = *system.metrics();
        Ok(Fonts {
            system,
            salt,
            generation: 0,
            metrics,
        })
    }

    /// The font system.
    pub fn system(&self) -> &FontSystem {
        &self.system
    }

    /// The font system, for shaping and fallback lookups. Changing the size
    /// or configuration must go through [`Fonts::set_scale_factor`],
    /// [`Fonts::set_size`] or [`Fonts::reconfigure`] so cached instances
    /// are rebuilt.
    pub fn system_mut(&mut self) -> &mut FontSystem {
        &mut self.system
    }

    /// Cell metrics at the current size.
    pub fn metrics(&self) -> &CellMetrics {
        &self.metrics
    }

    /// Changes whenever metrics or glyph choices change: instances cached
    /// under another generation must be rebuilt.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The shared font index.
    pub fn index(&self) -> &Arc<FontIndex> {
        self.system.index()
    }

    /// Change the display scale factor. Returns whether metrics changed.
    pub fn set_scale_factor(&mut self, scale: f32) -> bool {
        let changed = self.system.set_scale_factor(scale);
        self.changed(changed)
    }

    /// Change the font size in points. Returns whether metrics changed.
    pub fn set_size(&mut self, points: f32) -> bool {
        let changed = self.system.set_size(points);
        self.changed(changed)
    }

    /// Apply a new font configuration (keeps the old one on error).
    pub fn reconfigure(&mut self, spec: &FontSpec) -> Result<(), FontError> {
        self.system.reconfigure(spec)?;
        self.changed(true);
        Ok(())
    }

    fn changed(&mut self, changed: bool) -> bool {
        if changed {
            self.generation += 1;
            self.metrics = *self.system.metrics();
        }
        changed
    }

    /// The atlas entry of a glyph `cells` cells wide, rasterized on first
    /// use. `Ok(None)` when there is nothing to draw.
    pub fn glyph(
        &mut self,
        renderer: &mut Renderer,
        glyph: GlyphRef,
        cells: u8,
    ) -> Result<Option<AtlasGlyph>, AtlasReset> {
        self.scaled_glyph(renderer, glyph, cells, 1.0)
    }

    /// Like [`glyph`](Fonts::glyph), at `scale` times the font size (kitty
    /// text sizing): `cells` are cells of that size.
    pub fn scaled_glyph(
        &mut self,
        renderer: &mut Renderer,
        glyph: GlyphRef,
        cells: u8,
        scale: f32,
    ) -> Result<Option<AtlasGlyph>, AtlasReset> {
        let key = mix(self.salt, self.system.glyph_key(glyph, cells, scale));
        let system = &mut self.system;
        let mut storage = None;
        let slot = &mut storage;
        renderer.glyph(key, move || {
            *slot = system.rasterize(glyph, cells, scale);
            let slot: &Option<_> = slot;
            to_atlas(slot)
        })
    }

    /// The atlas entry of a decoration sprite `cells` cells wide.
    pub fn decoration(
        &mut self,
        renderer: &mut Renderer,
        decoration: Decoration,
        cells: u8,
    ) -> Result<Option<AtlasGlyph>, AtlasReset> {
        self.scaled_decoration(renderer, decoration, cells, 1.0)
    }

    /// Like [`decoration`](Fonts::decoration), for text at `scale` times
    /// the font size: `cells` are cells of that size.
    pub fn scaled_decoration(
        &mut self,
        renderer: &mut Renderer,
        decoration: Decoration,
        cells: u8,
        scale: f32,
    ) -> Result<Option<AtlasGlyph>, AtlasReset> {
        let key = mix(
            self.salt,
            self.system.decoration_key(decoration, cells, scale),
        );
        let system = &self.system;
        let mut storage = None;
        let slot = &mut storage;
        renderer.glyph(key, move || {
            *slot = system.rasterize_decoration(decoration, cells, scale);
            let slot: &Option<_> = slot;
            to_atlas(slot)
        })
    }
}

/// A font bitmap as the atlas wants it (borrowed).
fn to_atlas(bitmap: &Option<meltty_font::GlyphBitmap>) -> Option<GlyphBitmap<'_>> {
    let b = bitmap.as_ref()?;
    Some(GlyphBitmap {
        format: match b.kind {
            BitmapKind::Mask => GlyphFormat::Mask,
            BitmapKind::Color => GlyphFormat::Color,
        },
        width: b.width,
        height: b.height,
        left: b.left,
        top: b.top,
        data: &b.data,
    })
}

/// A bijective 64-bit mix of `key` for a given `salt` (splitmix64's
/// finalizer).
fn mix(salt: u64, key: u64) -> u64 {
    let mut z = key ^ salt;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_is_injective_per_salt() {
        let mut seen = std::collections::HashSet::new();
        for key in 0..10_000u64 {
            assert!(seen.insert(mix(7, key << 30)));
        }
        assert_ne!(mix(1, 42), mix(2, 42));
    }
}
