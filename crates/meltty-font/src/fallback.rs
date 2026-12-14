//! Font fallback: which face draws a character the primary font lacks.
//!
//! The chain for a style is: the primary face for that style → the
//! configured fallback families → the platform's symbol and CJK families
//! (see `platform`) → the emoji families. Characters that want emoji
//! presentation try the colour faces first. When the whole chain misses,
//! every installed face is scanned by coverage (monospace, regular faces
//! first). Results are cached per (character, style), misses included, so
//! each character costs at most one scan per configuration.

use std::sync::Arc;
use std::thread::JoinHandle;

use swash::proxy::CharmapProxy;
use swash::{CacheKey, FontRef};

use crate::builtin;
use crate::discovery::{FaceDescriptor, FontIndex};
use crate::emoji;
use crate::face::{self, DataCache, FaceId, FontData};
use crate::glyph::{GlyphRef, ShapedGlyph};
use crate::platform;
use crate::spec::Style;
use crate::system::{FastMap, FontSystem};

/// Per-configuration fallback state of a [`FontSystem`].
#[derive(Default)]
pub(crate) struct Fallback {
    /// Face chains by style index and emoji presentation, built on first
    /// use so families that are never needed are never opened.
    chains: [[Option<Arc<[FaceId]>>; 2]; 4],
    /// Resolved single characters. Independent of size.
    chars: FastMap<(char, Style), GlyphRef>,
    /// Positioned ASCII glyphs per style, for the hot path. Depends on the
    /// size, so cleared when it changes.
    ascii: Option<Box<[[Option<ShapedGlyph>; 128]; 4]>>,
    /// Coverage scanner over every installed face, built on first miss.
    scanner: Option<Scanner>,
    /// A scanner being prepared on a background thread.
    pending: Option<JoinHandle<Scanner>>,
}

impl Fallback {
    /// Forgets everything that depends on the configuration.
    pub fn reset(&mut self) {
        let scanner = self.scanner.take();
        let pending = self.pending.take();
        *self = Fallback {
            scanner,
            pending,
            ..Fallback::default()
        };
    }

    /// Forgets everything that depends on the font size.
    pub fn size_changed(&mut self) {
        self.ascii = None;
    }
}

impl FontSystem {
    /// The glyph for a single character in `style`, positioned at its cell
    /// origin. This is the fast path for cells holding one character: no
    /// shaping, cached per (character, style).
    pub fn glyph_for_char(&mut self, ch: char, style: Style) -> ShapedGlyph {
        if ch.is_ascii()
            && let Some(ascii) = &self.fallback.ascii
            && let Some(glyph) = ascii[style.index()][ch as usize]
        {
            return glyph;
        }
        let glyph = self.resolve_char(ch, style);
        let shaped = ShapedGlyph {
            glyph,
            cluster: 0,
            x: 0.0,
            y: 0.0,
            advance: self.advance_px(glyph),
        };
        if ch.is_ascii() {
            let ascii = self
                .fallback
                .ascii
                .get_or_insert_with(|| Box::new([[None; 128]; 4]));
            ascii[style.index()][ch as usize] = Some(shaped);
        }
        shaped
    }

    /// Which glyph draws `ch` in `style`, after fallback. Cached.
    pub fn resolve_char(&mut self, ch: char, style: Style) -> GlyphRef {
        if let Some(&glyph) = self.fallback.chars.get(&(ch, style)) {
            return glyph;
        }
        let glyph = self.resolve_char_uncached(ch, style);
        self.fallback.chars.insert((ch, style), glyph);
        glyph
    }

    fn resolve_char_uncached(&mut self, ch: char, style: Style) -> GlyphRef {
        if self.spec.builtin_glyphs && builtin::is_builtin(ch) {
            return GlyphRef::Builtin(ch);
        }
        let chain = self.chain(style, emoji::char_wants_emoji(ch));
        for &face in chain.iter() {
            let id = self.face(face).glyph_id(ch);
            if id != 0 {
                return GlyphRef::Font { face, id };
            }
        }
        match self.scan(ch, style) {
            Some(face) => GlyphRef::Font {
                face,
                id: self.face(face).glyph_id(ch),
            },
            None => {
                log::debug!("font: no font has U+{:04X}", ch as u32);
                GlyphRef::Tofu
            }
        }
    }

    /// The natural advance of a glyph in pixels at the current size.
    pub(crate) fn advance_px(&self, glyph: GlyphRef) -> f32 {
        match glyph {
            GlyphRef::Font { face, id } => self.face(face).advance(id) * self.units_to_px(face),
            GlyphRef::Builtin(_) | GlyphRef::Tofu => self.metrics.cell_width as f32,
        }
    }

    /// The fallback chain for a style; emoji chains start with the colour
    /// faces.
    pub(crate) fn chain(&mut self, style: Style, emoji: bool) -> Arc<[FaceId]> {
        if let Some(chain) = &self.fallback.chains[style.index()][emoji as usize] {
            return chain.clone();
        }
        let mut chain = Vec::new();
        if emoji {
            for family in self.spec.fallback.clone() {
                if let Some(face) = self.load_family(&family, Style::Regular)
                    && self.face(face).is_emoji()
                {
                    chain.push(face);
                }
            }
            chain.extend(self.emoji_faces());
            chain.extend(self.chain(style, false).iter());
        } else {
            chain.push(self.primary[style.index()]);
            for family in self.spec.fallback.clone() {
                match self.load_family(&family, style) {
                    Some(face) => chain.push(face),
                    None => log::warn!("font: fallback family {family:?} is not installed"),
                }
            }
            for family in platform::fallback_families() {
                if let Some(face) = self.load_family(family, style) {
                    chain.push(face);
                }
            }
            chain.extend(self.emoji_faces());
        }
        let mut seen = Vec::with_capacity(chain.len());
        chain.retain(|f| {
            let new = !seen.contains(f);
            seen.push(*f);
            new
        });
        if log::log_enabled!(log::Level::Debug) {
            let names: Vec<&str> = chain
                .iter()
                .map(|&f| self.face(f).desc.family.as_str())
                .collect();
            log::debug!("font: {style} fallback (emoji: {emoji}): {names:?}");
        }
        let chain: Arc<[FaceId]> = chain.into();
        self.fallback.chains[style.index()][emoji as usize] = Some(chain.clone());
        chain
    }

    /// The installed platform emoji faces, regular style only: colour
    /// glyphs are never synthesized bold or italic.
    fn emoji_faces(&mut self) -> Vec<FaceId> {
        let mut faces = Vec::new();
        for family in platform::emoji_families() {
            if let Some(face) = self.load_family(family, Style::Regular)
                && self.face(face).is_emoji()
            {
                faces.push(face);
            }
        }
        faces
    }

    /// Prepares the coverage scan of all installed faces on a background
    /// thread, so the first character no fallback family has does not
    /// stall the caller (opening and indexing every font file takes tens
    /// of milliseconds; a prepared scan takes well under one).
    ///
    /// Call it once the first frame is on screen. Does nothing if the scan
    /// is ready or being prepared; if the thread cannot be started, the
    /// scan is prepared on first use as before.
    pub fn prepare_fallback_scan(&mut self) {
        if self.fallback.scanner.is_some() || self.fallback.pending.is_some() {
            return;
        }
        let index = self.index.clone();
        let spawned = std::thread::Builder::new()
            .name("meltty-font-scan".into())
            .spawn(move || {
                let mut scanner = Scanner::new(&index);
                scanner.map_all(&mut DataCache::default());
                scanner
            });
        match spawned {
            Ok(handle) => self.fallback.pending = Some(handle),
            Err(e) => log::warn!("font: cannot start the fallback scan thread: {e}"),
        }
    }

    /// The coverage scanner: the prepared one, the one being prepared
    /// (waiting for it) or a new one.
    fn take_scanner(&mut self) -> Scanner {
        if let Some(scanner) = self.fallback.scanner.take() {
            return scanner;
        }
        if let Some(handle) = self.fallback.pending.take() {
            match handle.join() {
                Ok(scanner) => return scanner,
                Err(_) => log::warn!("font: the fallback scan thread failed"),
            }
        }
        Scanner::new(&self.index)
    }

    /// Scans every installed face for one that has `ch` and returns it
    /// loaded for `style`.
    pub(crate) fn scan(&mut self, ch: char, style: Style) -> Option<FaceId> {
        let mut scanner = self.take_scanner();
        let found = scanner.find(&mut self.data, ch);
        self.fallback.scanner = Some(scanner);
        let desc = found?;
        log::debug!(
            "font: U+{:04X} found by coverage scan in {}",
            ch as u32,
            desc.family
        );
        // Prefer the face of that family matching the style; fall back to
        // the scanned face itself if that one lacks the glyph.
        if let Some(face) = self.load_family(&desc.family, style)
            && self.face(face).glyph_id(ch) != 0
        {
            return Some(face);
        }
        self.load_styled(desc, style)
    }
}

/// Every installed face, in the order a coverage scan tries them, with the
/// font data mapped on first use.
struct Scanner {
    candidates: Vec<Candidate>,
}

struct Candidate {
    desc: FaceDescriptor,
    /// `None` until first used; `Some(None)` if the face is unusable.
    font: Option<Option<MappedFace>>,
}

struct MappedFace {
    data: Arc<FontData>,
    offset: u32,
    key: CacheKey,
    charmap: CharmapProxy,
}

impl Scanner {
    fn new(index: &FontIndex) -> Scanner {
        let start = std::time::Instant::now();
        let mut candidates: Vec<Candidate> = index
            .faces()
            .filter_map(FaceDescriptor::new)
            .filter(|d| !platform::is_placeholder_family(&d.family))
            .map(|desc| Candidate { desc, font: None })
            .collect();
        // Visible families first, monospace first, regular upright first,
        // then by name so the order is stable.
        candidates.sort_by_cached_key(|c| {
            let d = &c.desc;
            (
                d.family.starts_with('.'),
                !d.monospaced,
                d.italic,
                d.weight.abs_diff(400),
                d.family.to_lowercase(),
                d.path.clone(),
                d.index,
            )
        });
        log::debug!(
            "font: coverage scanner over {} faces ready in {:.1?}",
            candidates.len(),
            start.elapsed()
        );
        Scanner { candidates }
    }

    /// Maps and indexes every candidate now instead of on first use.
    fn map_all(&mut self, data: &mut DataCache) {
        let start = std::time::Instant::now();
        for candidate in &mut self.candidates {
            candidate.map(data);
        }
        log::debug!(
            "font: {} faces mapped for the coverage scan in {:.1?}",
            self.candidates.len(),
            start.elapsed()
        );
    }

    fn find(&mut self, data: &mut DataCache, ch: char) -> Option<FaceDescriptor> {
        let start = std::time::Instant::now();
        for candidate in &mut self.candidates {
            let Some(font) = candidate.map(data) else {
                continue;
            };
            let font_ref = FontRef {
                data: &font.data,
                offset: font.offset,
                key: font.key,
            };
            if font.charmap.materialize(&font_ref).map(ch) != 0 {
                log::trace!("font: coverage scan took {:.1?}", start.elapsed());
                return Some(candidate.desc.clone());
            }
        }
        log::trace!("font: coverage scan took {:.1?}", start.elapsed());
        None
    }
}

impl Candidate {
    /// The mapped face, mapping it on first use; `None` if unusable.
    fn map(&mut self, data: &mut DataCache) -> Option<&MappedFace> {
        self.font
            .get_or_insert_with(|| {
                let data = data.get(&self.desc.path)?;
                let font = FontRef::from_index(&data, self.desc.index as usize)?;
                if !face::is_drawable(&font) {
                    return None;
                }
                let (offset, key) = (font.offset, font.key);
                let charmap = CharmapProxy::from_font(&font);
                Some(MappedFace {
                    data,
                    offset,
                    key,
                    charmap,
                })
            })
            .as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::FontSpec;
    use crate::system::tests::{system, system_index};

    fn family_of(fs: &FontSystem, glyph: GlyphRef) -> String {
        let face = glyph.face().expect("a font glyph");
        fs.face_descriptor(face).unwrap().family.clone()
    }

    #[test]
    fn builtin_glyphs_win_unless_disabled() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        for style in Style::ALL {
            assert_eq!(fs.resolve_char('┼', style), GlyphRef::Builtin('┼'));
        }
        let run = fs.shape_run("─┼─", Style::Regular);
        let glyphs: Vec<_> = run.iter().map(|g| (g.glyph, g.cluster)).collect();
        assert_eq!(
            glyphs,
            [
                (GlyphRef::Builtin('─'), 0),
                (GlyphRef::Builtin('┼'), 3),
                (GlyphRef::Builtin('─'), 6)
            ]
        );
        let m = *fs.metrics();
        let b = fs.rasterize(GlyphRef::Builtin('┼'), 1, 1.0).unwrap();
        assert_eq!(
            (b.width, b.height, b.left, b.top),
            (m.cell_width, m.cell_height, 0, m.baseline as i32)
        );

        let spec = FontSpec {
            builtin_glyphs: false,
            ..fs.spec().clone()
        };
        fs.reconfigure(&spec).unwrap();
        // Menlo and most monospace fonts have box drawing glyphs.
        assert!(matches!(
            fs.resolve_char('┼', Style::Regular),
            GlyphRef::Font { .. }
        ));
    }

    #[test]
    fn ascii_comes_from_the_primary_font() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        for style in Style::ALL {
            let g = fs.glyph_for_char('A', style);
            assert_eq!(g.glyph.face(), Some(fs.primary[style.index()]));
            assert!((g.advance - fs.metrics().advance).abs() < 0.01);
            // Cached: same answer again.
            assert_eq!(fs.glyph_for_char('A', style), g);
        }
    }

    #[test]
    fn emoji_resolve_to_a_colour_face() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        if !platform::emoji_families()
            .iter()
            .any(|f| fs.index.has_family(f))
        {
            eprintln!("skipping: no colour emoji font installed");
            return;
        }
        for style in [Style::Regular, Style::BoldItalic] {
            let g = fs.resolve_char('😀', style);
            let face = g.face().expect("emoji found");
            assert!(fs.is_color_face(face), "{}", family_of(&fs, g));
            // Never a synthesized variant of the emoji font.
            assert_eq!(face, fs.resolve_char('😀', Style::Regular).face().unwrap());
        }
    }

    #[test]
    fn han_resolves_to_a_cjk_face() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let g = fs.resolve_char('中', Style::Regular);
        let GlyphRef::Font { face, .. } = g else {
            eprintln!("skipping: no CJK font installed");
            return;
        };
        assert!(!fs.primary.contains(&face) || fs.face(face).glyph_id('中') != 0);
        let family = family_of(&fs, g);
        let cjk_installed: Vec<&str> = platform::fallback_families()
            .into_iter()
            .filter(|f| {
                let l = f.to_lowercase();
                ["cjk", "pingfang", "hiragino", "gothic", "han", "wenquanyi"]
                    .iter()
                    .any(|k| l.contains(k))
            })
            .filter(|f| fs.index.has_family(f))
            .collect();
        if !cjk_installed.is_empty() {
            assert!(
                cjk_installed
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&family)),
                "{family} not in {cjk_installed:?}"
            );
        }
        // Bold Han text gets a bold (real or synthetic) face.
        let bold = fs.resolve_char('中', Style::Bold).face().unwrap();
        let bold_face = fs.face(bold);
        assert!(
            bold_face.synthetic_bold
                || bold_face.desc.weight >= 600
                || !bold_face.coords.is_empty()
        );
    }

    #[test]
    fn configured_fallback_comes_before_platform_families() {
        let index = system_index();
        let Some(cjk) = ["Hiragino Sans", "Noto Sans CJK JP", "PingFang TC"]
            .into_iter()
            .find(|f| index.has_family(f))
        else {
            eprintln!("skipping: no suitable CJK family installed");
            return;
        };
        let spec = FontSpec {
            fallback: vec![cjk.to_owned(), "Not Installed At All".to_owned()],
            ..FontSpec::default()
        };
        let mut fs = system(&spec, 1.0).unwrap();
        let g = fs.resolve_char('中', Style::Regular);
        assert!(family_of(&fs, g).eq_ignore_ascii_case(cjk));
    }

    #[test]
    fn unassigned_codepoints_are_tofu() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        for ch in ['\u{0378}', '\u{0379}', '\u{E01F0}'] {
            assert_eq!(
                fs.resolve_char(ch, Style::Regular),
                GlyphRef::Tofu,
                "{ch:?}"
            );
            let g = fs.glyph_for_char(ch, Style::Bold);
            assert_eq!(g.glyph, GlyphRef::Tofu);
            assert_eq!(g.advance, fs.metrics().cell_width as f32);
        }
    }

    #[test]
    fn coverage_scan_finds_rare_scripts() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        // Linear B: in no platform fallback family, but often installed.
        let ch = '\u{10000}';
        let index = fs.index.clone();
        let covered = index.faces().filter_map(FaceDescriptor::new).any(|d| {
            !platform::is_placeholder_family(&d.family)
                && fs.data.get(&d.path).is_some_and(|data| {
                    FontRef::from_index(&data, d.index as usize)
                        .is_some_and(|font| font.charmap().map(ch) != 0)
                })
        });
        let g = fs.resolve_char(ch, Style::Regular);
        if covered {
            let face = g.face().expect("scan finds the face");
            assert_ne!(fs.face(face).glyph_id(ch), 0);
        } else {
            assert_eq!(g, GlyphRef::Tofu);
        }
    }

    #[test]
    fn background_scan_gives_the_same_answers() {
        let Some(mut lazy) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let mut prepared = system(&FontSpec::default(), 1.0).unwrap();
        prepared.prepare_fallback_scan();
        prepared.prepare_fallback_scan();
        assert!(prepared.fallback.pending.is_some());
        let describe = |fs: &FontSystem, g: GlyphRef| match g {
            GlyphRef::Font { face, id } => Some((
                fs.face_descriptor(face).unwrap().postscript_name.clone(),
                id,
            )),
            _ => None,
        };
        for ch in ['\u{10000}', '\u{0378}', '\u{16A0}', '\u{E01F0}'] {
            let (a, b) = (
                lazy.resolve_char(ch, Style::Regular),
                prepared.resolve_char(ch, Style::Regular),
            );
            assert_eq!(describe(&lazy, a), describe(&prepared, b), "{ch:?}");
        }
        // The unassigned code point needed the scan, which is now ready.
        assert!(prepared.fallback.pending.is_none());
        assert!(prepared.fallback.scanner.is_some());
        prepared.prepare_fallback_scan();
        assert!(prepared.fallback.pending.is_none());
        // A reconfiguration keeps the scanner.
        prepared.reconfigure(&FontSpec::default()).unwrap();
        assert!(prepared.fallback.scanner.is_some());
    }

    #[test]
    fn reconfigure_resets_fallback() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let before = fs.resolve_char('中', Style::Regular);
        fs.reconfigure(&FontSpec::default()).unwrap();
        assert!(fs.fallback.chars.is_empty());
        assert_eq!(fs.resolve_char('中', Style::Regular), before);
    }
}
