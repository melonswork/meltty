//! [`FontSystem`]: the font subsystem as the rest of meltty sees it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::discovery::{DiscoveryOptions, FaceDescriptor, FontIndex};
use crate::face::{DataCache, Face, FaceId, Variant};
use crate::fallback::Fallback;
use crate::metrics::CellMetrics;
use crate::platform;
use crate::raster::Raster;
use crate::shape::Shaping;
use crate::spec::{FontSpec, Style};

/// Errors building a [`FontSystem`].
#[derive(Debug, thiserror::Error)]
pub enum FontError {
    /// Not a single usable font face was found.
    #[error("no usable font found ({faces} faces discovered)")]
    NoFont {
        /// How many faces discovery found (0 when no font is installed).
        faces: usize,
    },
}

/// A face picked for one of the four styles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleFace {
    /// The face's file and names.
    pub face: FaceDescriptor,
    /// Bold is produced by emboldening the outlines.
    pub synthetic_bold: bool,
    /// Italic is produced by slanting the outlines.
    pub synthetic_italic: bool,
    /// Bold or italic is produced by a variable font axis.
    pub variable: bool,
}

/// A `HashMap` with a fast, non-cryptographic hasher for the caches.
pub(crate) type FastMap<K, V> = HashMap<K, V, foldhash::fast::RandomState>;

/// Fonts, metrics, glyph lookup and rasterization for one display scale.
///
/// Built from a [`FontSpec`]; changing the size (font zoom) or the scale
/// factor (moving to another monitor) is cheap and keeps all faces.
pub struct FontSystem {
    pub(crate) index: Arc<FontIndex>,
    pub(crate) spec: FontSpec,
    pub(crate) scale_factor: f32,
    pub(crate) metrics: CellMetrics,
    pub(crate) data: DataCache,
    pub(crate) faces: Vec<Face>,
    face_ids: HashMap<(PathBuf, u32, Variant), FaceId>,
    /// The face for each [`Style`], by [`Style::index`].
    pub(crate) primary: [FaceId; 4],
    /// Advance of the primary face used for the cell width, font units.
    primary_advance: f32,
    pub(crate) fallback: Fallback,
    pub(crate) shaping: Shaping,
    pub(crate) raster: Raster,
    /// Glyphs are laid out by their advances, not on cells (see
    /// [`FontSystem::set_proportional`]).
    pub(crate) proportional: bool,
}

impl std::fmt::Debug for FontSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontSystem")
            .field("family", &self.face(self.primary[0]).desc.family)
            .field("size", &self.spec.size)
            .field("scale_factor", &self.scale_factor)
            .field("metrics", &self.metrics)
            .finish_non_exhaustive()
    }
}

/// Weight requested for bold faces.
const BOLD_WEIGHT: u16 = 700;
/// Faces at least this heavy count as real bold faces.
const MIN_BOLD_WEIGHT: u16 = 600;

impl FontSystem {
    /// Discovers system fonts (using the on-disk index) and builds a font
    /// system for `scale_factor` (device pixels per logical pixel).
    pub fn new(spec: &FontSpec, scale_factor: f32) -> Result<FontSystem, FontError> {
        let index = FontIndex::load(&DiscoveryOptions::for_spec(spec));
        Self::with_index(Arc::new(index), spec, scale_factor)
    }

    /// Builds a font system from an already loaded index, e.g. one shared
    /// by all windows of the process.
    pub fn with_index(
        index: Arc<FontIndex>,
        spec: &FontSpec,
        scale_factor: f32,
    ) -> Result<FontSystem, FontError> {
        let mut system = FontSystem {
            index,
            spec: spec.sanitized(),
            scale_factor: sanitize_scale(scale_factor),
            metrics: CellMetrics::compute(&Default::default(), 0.0, 1.0, 1.0, 1.0),
            data: DataCache::default(),
            faces: Vec::new(),
            face_ids: HashMap::new(),
            primary: [FaceId(0); 4],
            primary_advance: 0.0,
            fallback: Fallback::default(),
            shaping: Shaping::default(),
            raster: Raster::default(),
            proportional: false,
        };
        system.load_primary()?;
        Ok(system)
    }

    /// Applies a changed configuration (e.g. after a config reload),
    /// keeping already loaded faces. On error the previous fonts stay.
    ///
    /// Metrics, glyph choices and positions may change, so cells must be
    /// shaped again. Every glyph gets a new [`glyph_key`](Self::glyph_key),
    /// so bitmaps cached under old keys are simply never asked for again.
    pub fn reconfigure(&mut self, spec: &FontSpec) -> Result<(), FontError> {
        let old_spec = std::mem::replace(&mut self.spec, spec.sanitized());
        let old_primary = self.primary;
        let old_advance = self.primary_advance;
        if let Err(e) = self.load_primary() {
            self.spec = old_spec;
            self.primary = old_primary;
            self.primary_advance = old_advance;
            self.update_metrics();
            return Err(e);
        }
        self.fallback.reset();
        self.shaping.clear();
        self.raster.config_changed();
        Ok(())
    }

    /// Lay text out by the glyphs' advances instead of on the cell grid,
    /// for user interface text in a proportional font (the settings
    /// window): every glyph is rasterized at its natural size and place
    /// (fallback glyphs are not fitted into cells), and spaces come out of
    /// [`shape_run`](Self::shape_run) as glyphs too, so the advance of
    /// every cluster is known. Off by default.
    ///
    /// Glyphs are drawn at `pen + (x, -y)` and the pen moves on by each
    /// glyph's [`advance`](crate::ShapedGlyph::advance). Changing the mode
    /// gives every glyph a new key.
    pub fn set_proportional(&mut self, proportional: bool) {
        if self.proportional != proportional {
            self.proportional = proportional;
            self.shaping.clear();
            self.raster.config_changed();
        }
    }

    /// Whether text is laid out by advances ([`set_proportional`]).
    ///
    /// [`set_proportional`]: Self::set_proportional
    pub fn is_proportional(&self) -> bool {
        self.proportional
    }

    /// Cell metrics at the current size and scale factor.
    pub fn metrics(&self) -> &CellMetrics {
        &self.metrics
    }

    /// The configuration in effect (with numeric fields clamped).
    pub fn spec(&self) -> &FontSpec {
        &self.spec
    }

    /// The font index this system looks faces up in.
    pub fn index(&self) -> &Arc<FontIndex> {
        &self.index
    }

    /// Font size in points.
    pub fn size(&self) -> f32 {
        self.spec.size
    }

    /// Changes the font size in points (font zoom). Cheap: only metrics are
    /// recomputed. Returns whether anything changed.
    pub fn set_size(&mut self, points: f32) -> bool {
        let spec = FontSpec {
            size: points,
            ..self.spec.clone()
        }
        .sanitized();
        if spec.size == self.spec.size {
            return false;
        }
        self.spec.size = spec.size;
        self.update_metrics();
        true
    }

    /// The display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Changes the display scale factor (the window moved to another
    /// monitor). Cheap: only metrics are recomputed. Returns whether
    /// anything changed.
    pub fn set_scale_factor(&mut self, scale_factor: f32) -> bool {
        let scale_factor = sanitize_scale(scale_factor);
        if scale_factor == self.scale_factor {
            return false;
        }
        self.scale_factor = scale_factor;
        self.update_metrics();
        true
    }

    /// Font size in physical pixels per em.
    pub fn pixel_size(&self) -> f32 {
        platform::points_to_pixels(self.spec.size, self.scale_factor)
    }

    /// The face used for a style, and how bold/italic is produced.
    pub fn style_face(&self, style: Style) -> StyleFace {
        let face = self.face(self.primary[style.index()]);
        StyleFace {
            face: face.desc.clone(),
            synthetic_bold: face.synthetic_bold,
            synthetic_italic: face.synthetic_italic,
            variable: !face.coords.is_empty(),
        }
    }

    /// The file and names of a loaded face, e.g. for logging which fallback
    /// font a glyph came from.
    pub fn face_descriptor(&self, face: FaceId) -> Option<&FaceDescriptor> {
        self.faces.get(face.index()).map(|f| &f.desc)
    }

    /// Whether a loaded face has colour glyphs (an emoji font).
    pub fn is_color_face(&self, face: FaceId) -> bool {
        self.faces.get(face.index()).is_some_and(Face::is_emoji)
    }

    pub(crate) fn face(&self, id: FaceId) -> &Face {
        &self.faces[id.index()]
    }

    /// Scale from font units of `face` to pixels at the current size.
    pub(crate) fn units_to_px(&self, face: FaceId) -> f32 {
        self.pixel_size() / self.face(face).metrics.units_per_em.max(1.0)
    }

    fn update_metrics(&mut self) {
        let face = &self.faces[self.primary[0].index()];
        self.metrics = CellMetrics::compute(
            &face.metrics,
            self.primary_advance,
            self.pixel_size(),
            self.spec.line_height,
            self.spec.cell_width,
        );
        self.fallback.size_changed();
        self.shaping.clear();
        self.raster.size_changed();
    }

    /// Picks the regular face and derives the bold, italic and bold italic
    /// ones from it.
    fn load_primary(&mut self) -> Result<(), FontError> {
        let regular = self.find_regular()?;
        let regular_family = regular.family.clone();
        let regular_id = self
            .load_face(regular, Variant::default())
            .ok_or(FontError::NoFont {
                faces: self.index.len(),
            })?;
        log::info!("font: regular: {}", self.face(regular_id).describe());
        self.primary = [regular_id; 4];
        for style in [Style::Bold, Style::Italic, Style::BoldItalic] {
            let id = self.load_style(style, &regular_family, regular_id);
            log::info!("font: {style}: {}", self.face(id).describe());
            self.primary[style.index()] = id;
        }
        self.primary_advance = cell_advance(self.face(regular_id));
        self.update_metrics();
        Ok(())
    }

    fn find_regular(&self) -> Result<FaceDescriptor, FontError> {
        let no_font = || FontError::NoFont {
            faces: self.index.len(),
        };
        if let Some(family) = self.spec.family.as_deref() {
            if let Some(face) = self.index.query(family, 400, false) {
                return FaceDescriptor::new(face).ok_or_else(no_font);
            }
            log::warn!("font: family {family:?} is not installed, using the default");
        }
        // The system's choice for `monospace` (fontconfig on Linux) wins
        // over meltty's own list of popular coding fonts.
        let defaults = self
            .index
            .monospace_aliases()
            .iter()
            .map(String::as_str)
            .chain(platform::default_families().iter().copied());
        for family in defaults {
            if let Some(face) = self.index.query(family, 400, false) {
                return FaceDescriptor::new(face).ok_or_else(no_font);
            }
        }
        // Any monospace face, preferring regular upright ones of visible
        // families; then anything at all.
        let score = |f: &fontdb::FaceInfo| {
            let hidden = f.families.first().is_none_or(|n| n.0.starts_with('.'));
            let placeholder = f
                .families
                .first()
                .is_some_and(|n| platform::is_placeholder_family(&n.0));
            (
                placeholder,
                !f.monospaced,
                hidden,
                f.style != fontdb::Style::Normal,
                f.weight.0.abs_diff(400),
            )
        };
        let best = self.index.faces().min_by_key(|f| score(f));
        best.and_then(FaceDescriptor::new).ok_or_else(no_font)
    }

    /// The face for a non-regular style: the configured family override or
    /// the regular family, with whatever bold/italic the face lacks
    /// produced by a variable axis or synthesized.
    fn load_style(&mut self, style: Style, regular_family: &str, regular: FaceId) -> FaceId {
        if let Some(family) = self.spec.family_for(style).map(str::to_owned) {
            if let Some(id) = self.load_family(&family, style) {
                return id;
            }
            if self.spec.family.as_deref() != Some(family.as_str()) {
                log::warn!("font: {style} family {family:?} is not installed");
            }
        }
        self.load_family(regular_family, style)
            .unwrap_or_else(|| self.synthesize(regular, style))
    }

    /// The best face of `family` for `style`, with missing bold/italic
    /// produced by variation axes or synthesis. `None` if the family is not
    /// installed or its file is unusable.
    pub(crate) fn load_family(&mut self, family: &str, style: Style) -> Option<FaceId> {
        let weight = if style.is_bold() { BOLD_WEIGHT } else { 400 };
        let info = self.index.query(family, weight, style.is_italic())?;
        let desc = FaceDescriptor::new(info)?;
        self.load_styled(desc, style)
    }

    /// Loads a face for `style`, synthesizing what the face lacks.
    pub(crate) fn load_styled(&mut self, desc: FaceDescriptor, style: Style) -> Option<FaceId> {
        let mut variant = Variant {
            coords: Vec::new(),
            synthetic_bold: style.is_bold() && desc.weight < MIN_BOLD_WEIGHT,
            synthetic_italic: style.is_italic() && !desc.italic,
        };
        if variant.synthetic_bold || variant.synthetic_italic {
            self.apply_axes(&desc, &mut variant);
        }
        self.load_face(desc, variant)
    }

    /// Replaces synthetic bold/italic by variation axes when the face is a
    /// variable font with `wght`, `ital` or `slnt` axes.
    fn apply_axes(&mut self, desc: &FaceDescriptor, variant: &mut Variant) {
        let Some(data) = self.data.get(&desc.path) else {
            return;
        };
        let mut coords: Vec<i16> = Vec::new();
        let mut merge = |axis: &[u8; 4], value: f32| -> bool {
            match Face::axis_coords(&data, desc.index, axis, value) {
                Some(c) => {
                    coords.resize(c.len().max(coords.len()), 0);
                    for (dst, src) in coords.iter_mut().zip(c) {
                        if src != 0 {
                            *dst = src;
                        }
                    }
                    true
                }
                None => false,
            }
        };
        if variant.synthetic_bold && merge(b"wght", BOLD_WEIGHT as f32) {
            variant.synthetic_bold = false;
        }
        if variant.synthetic_italic && (merge(b"ital", 1.0) || merge(b"slnt", -12.0)) {
            variant.synthetic_italic = false;
        }
        variant.coords = coords;
    }

    /// The regular face with synthetic bold and/or italic.
    fn synthesize(&mut self, regular: FaceId, style: Style) -> FaceId {
        let face = self.face(regular);
        let variant = Variant {
            coords: face.coords.clone(),
            synthetic_bold: style.is_bold(),
            synthetic_italic: style.is_italic(),
        };
        let desc = face.desc.clone();
        self.load_face(desc, variant).unwrap_or(regular)
    }

    /// Loads a face, or returns the already loaded one.
    pub(crate) fn load_face(&mut self, desc: FaceDescriptor, variant: Variant) -> Option<FaceId> {
        let key = (desc.path.clone(), desc.index, variant);
        if let Some(&id) = self.face_ids.get(&key) {
            return Some(id);
        }
        let id = FaceId(u16::try_from(self.faces.len()).ok()?);
        let data = self.data.get(&desc.path)?;
        let face = Face::new(data, desc, key.2.clone())?;
        self.faces.push(face);
        self.face_ids.insert(key, id);
        Some(id)
    }
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.25, 16.0)
    } else {
        log::warn!("font: invalid scale factor {scale}, using 1");
        1.0
    }
}

/// The advance that defines the cell width, in font units: the advance of
/// `0` for fixed-pitch fonts, else the widest printable ASCII character so
/// proportional fonts never overlap.
fn cell_advance(face: &Face) -> f32 {
    let zero = face.glyph_id('0');
    let advance = |ch: char| match face.glyph_id(ch) {
        0 => 0.0,
        gid => face.advance(gid),
    };
    let ascii_max = (b'!'..=b'~')
        .map(|b| advance(b as char))
        .fold(0.0, f32::max);
    if zero != 0 {
        let zero_advance = face.advance(zero);
        // A fixed-pitch font has (almost) every ASCII advance equal.
        if zero_advance > 0.0 && ascii_max <= zero_advance * 1.05 {
            return zero_advance;
        }
    }
    if ascii_max > 0.0 {
        ascii_max
    } else {
        face.metrics.units_per_em * 0.6
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::OnceLock;

    /// The system font index, shared by all tests (no on-disk index so
    /// tests never touch the user's cache).
    pub(crate) fn system_index() -> Arc<FontIndex> {
        static INDEX: OnceLock<Arc<FontIndex>> = OnceLock::new();
        INDEX
            .get_or_init(|| {
                Arc::new(FontIndex::load(&DiscoveryOptions {
                    index_path: None,
                    ..DiscoveryOptions::default()
                }))
            })
            .clone()
    }

    /// A font system over the system fonts, or `None` (test skipped) when
    /// the machine has no fonts at all.
    pub(crate) fn system(spec: &FontSpec, scale: f32) -> Option<FontSystem> {
        let index = system_index();
        if index.is_empty() {
            eprintln!("skipping: no fonts installed");
            return None;
        }
        Some(FontSystem::with_index(index, spec, scale).expect("fonts are installed"))
    }

    #[test]
    fn font_system_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<FontSystem>();
    }

    #[test]
    fn default_font_has_sane_metrics() {
        let Some(fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let m = *fs.metrics();
        let px = fs.pixel_size();
        assert!(px > 10.0);
        // A monospace cell is roughly 0.5–0.7 em wide and 1.1–1.5 em tall.
        assert!(
            (px * 0.4..px * 0.8).contains(&(m.cell_width as f32)),
            "{m:?}"
        );
        assert!(
            (px * 1.0..px * 1.7).contains(&(m.cell_height as f32)),
            "{m:?}"
        );
        assert!(m.baseline > m.cell_height / 2 && m.baseline < m.cell_height);
        assert!(m.underline_position >= m.baseline);
        assert!(m.underline_position + m.underline_thickness <= m.cell_height);
        assert!(m.strikeout_position < m.baseline);
        assert!(m.strikeout_position > m.baseline / 4);
    }

    #[test]
    fn size_and_scale_changes_recompute_metrics() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let m1 = *fs.metrics();
        assert!(fs.set_scale_factor(2.0));
        assert!(!fs.set_scale_factor(2.0));
        let m2 = *fs.metrics();
        assert!(m2.cell_height >= m1.cell_height * 2 - 1);
        assert!(m2.cell_height <= m1.cell_height * 2 + 1);
        let size = fs.size();
        assert!(fs.set_size(size * 2.0));
        assert!(fs.metrics().cell_width > m2.cell_width);
        assert!(fs.set_size(size));
        assert_eq!(fs.metrics(), &m2);
        assert!(!fs.set_size(f32::NAN) || fs.size() == FontSpec::DEFAULT_SIZE);
    }

    #[test]
    fn styles_get_faces() {
        let Some(fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let regular = fs.style_face(Style::Regular);
        assert!(!regular.synthetic_bold && !regular.synthetic_italic);
        for style in [Style::Bold, Style::Italic, Style::BoldItalic] {
            let face = fs.style_face(style);
            let real = face.face.postscript_name != regular.face.postscript_name || face.variable;
            if !real {
                assert_eq!(face.synthetic_bold, style.is_bold(), "{style}");
                assert_eq!(face.synthetic_italic, style.is_italic(), "{style}");
            }
        }
    }

    #[test]
    fn unknown_family_falls_back_to_defaults() {
        let spec = FontSpec {
            family: Some("Surely Not An Installed Family".into()),
            ..FontSpec::default()
        };
        let Some(fs) = system(&spec, 1.0) else {
            return;
        };
        let default = system(&FontSpec::default(), 1.0).unwrap();
        assert_eq!(
            fs.style_face(Style::Regular),
            default.style_face(Style::Regular)
        );
    }

    #[test]
    fn the_systems_monospace_choice_beats_the_built_in_list() {
        // An installed family from the built-in list, and another one the
        // system prefers for `monospace`.
        let index = system_index();
        let Some(listed) = platform::default_families()
            .iter()
            .find_map(|f| index.query(f, 400, false))
        else {
            eprintln!("skipping: no family of the built-in list installed");
            return;
        };
        let fontdb::Source::File(listed) = &listed.source else {
            return;
        };
        let preferred = std::path::PathBuf::from(crate::colr::tests::TEST_FONT_PATH);
        let load = |aliases: Vec<String>| {
            let files = [listed.clone(), preferred.clone()];
            let mut index = FontIndex::load(&DiscoveryOptions::files_only(files));
            index.set_monospace_aliases(aliases);
            let fs = FontSystem::with_index(Arc::new(index), &FontSpec::default(), 1.0).unwrap();
            fs.style_face(Style::Regular).face.family
        };
        let builtin = load(Vec::new());
        assert!(platform::default_families().contains(&builtin.as_str()));
        let other = FontIndex::load(&DiscoveryOptions::files_only([preferred.clone()])).families()
            [0]
        .to_owned();
        assert_eq!(load(vec!["Not Installed".into(), other.clone()]), other);
        // Nothing the system prefers is installed: the built-in list.
        assert_eq!(load(vec!["Not Installed".into()]), builtin);
    }

    #[test]
    fn menlo_has_real_styles() {
        let index = system_index();
        if !index.has_family("Menlo") {
            eprintln!("skipping: Menlo not installed");
            return;
        }
        let spec = FontSpec {
            family: Some("menlo".into()),
            ..FontSpec::default()
        };
        let fs = system(&spec, 2.0).unwrap();
        for style in Style::ALL {
            let face = fs.style_face(style);
            assert_eq!(face.face.family, "Menlo");
            assert!(!face.synthetic_bold && !face.synthetic_italic, "{style}");
        }
        assert_eq!(
            fs.style_face(Style::BoldItalic).face.postscript_name,
            "Menlo-BoldItalic"
        );
        // Menlo at 13 pt, 2x: 26 px; advance 1233/2048 em.
        assert_eq!(fs.metrics().cell_width, 16);
        assert_eq!(fs.metrics().cell_height, 30);
    }

    #[test]
    fn reconfigure_keeps_working() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let spec = FontSpec {
            line_height: 1.5,
            ..FontSpec::default()
        };
        let before = fs.metrics().cell_height;
        fs.reconfigure(&spec).unwrap();
        assert!(fs.metrics().cell_height > before);
    }
}
