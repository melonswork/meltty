//! Shaping: the text of a run of cells → positioned glyphs, with
//! ligatures, combining marks and emoji sequences, split across fallback
//! faces where the primary face lacks characters.
//!
//! A run is segmented into grapheme clusters; each cluster gets the first
//! face of the fallback chain that covers all of it (swash's cluster
//! mapping, which also tries the NFC and NFD forms). Consecutive clusters
//! with the same face are shaped together, so ligatures form within a face
//! but never across a fallback boundary. Results are cached per
//! (text, style).

use std::hash::BuildHasher;
use std::ops::Range;

use swash::Setting;
use swash::shape::ShapeContext;
use swash::text::cluster::{CharCluster, Parser, Status, Token};
use swash::text::{Codepoint, Script};
use swash::{FontRef, tag_from_bytes};

use crate::emoji;
use crate::face::FaceId;
use crate::glyph::{GlyphRef, ShapedGlyph, ShapedRun};
use crate::spec::Style;
use crate::system::{FastMap, FontSystem};

/// Entries per generation of the run cache. Two generations are kept, so
/// up to twice this many runs stay cached; a run used in the current
/// generation survives the next rollover.
const RUN_CACHE_GENERATION: usize = 4096;

/// Runs longer than this (bytes) are shaped but not cached.
const MAX_CACHED_RUN: usize = 4096;

/// Shaping state of a [`FontSystem`].
pub(crate) struct Shaping {
    ctx: ShapeContext,
    cache: RunCache,
    /// Scratch buffers reused between runs.
    segments: Vec<Segment>,
    glyphs: Vec<ShapedGlyph>,
}

impl Default for Shaping {
    fn default() -> Self {
        Shaping {
            ctx: ShapeContext::with_max_entries(16),
            cache: RunCache::default(),
            segments: Vec::new(),
            glyphs: Vec::new(),
        }
    }
}

impl Shaping {
    /// Forgets all shaped runs (after a size or configuration change).
    pub fn clear(&mut self) {
        self.cache.clear();
    }
}

/// How one stretch of a run is drawn.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Choice {
    /// Shaped with a face.
    Face(FaceId),
    /// A single glyph that needs no shaping (built-in or tofu).
    Glyph(GlyphRef),
}

#[derive(Clone, Debug)]
struct Segment {
    range: Range<usize>,
    choice: Choice,
}

impl FontSystem {
    /// Shapes the text of a run of cells drawn in one style, typically all
    /// cells of a row with the same bold/italic attributes.
    ///
    /// `text` is the cells' text concatenated, one grapheme cluster per
    /// cell. Each returned glyph names, as a byte offset into `text`, the
    /// cluster (and so the cell) it belongs to; see [`ShapedGlyph`] for how
    /// to position it. Ligatures belong to their first cell and may be
    /// wider than it. Plain spaces produce no glyphs; neither do control
    /// characters.
    ///
    /// Cached: shaping the same text in the same style again only costs a
    /// hash lookup until the size or configuration changes.
    pub fn shape_run(&mut self, text: &str, style: Style) -> ShapedRun {
        let cacheable = text.len() <= MAX_CACHED_RUN;
        let hash = self.shaping.cache.hash(text, style);
        if cacheable && let Some(run) = self.shaping.cache.get(hash, text, style) {
            return run;
        }
        self.shape_uncached(text, style);
        let run: ShapedRun = self.shaping.glyphs.as_slice().into();
        if cacheable {
            self.shaping.cache.insert(hash, text, style, run.clone());
        }
        run
    }

    /// Positioned glyphs for the text of a single cell: one grapheme
    /// cluster, possibly with combining marks, variation selectors or a ZWJ
    /// emoji sequence. Emoji presentation picks a colour emoji face.
    ///
    /// Equivalent to [`shape_run`](Self::shape_run) on one cluster; for a
    /// cell holding a single character [`glyph_for_char`](Self::glyph_for_char)
    /// is faster.
    pub fn shape_cluster(&mut self, text: &str, style: Style) -> ShapedRun {
        self.shape_run(text, style)
    }

    /// Shapes `text` into `self.shaping.glyphs`.
    fn shape_uncached(&mut self, text: &str, style: Style) {
        let mut segments = std::mem::take(&mut self.shaping.segments);
        segments.clear();
        self.segment(text, style, &mut segments);

        let mut glyphs = std::mem::take(&mut self.shaping.glyphs);
        glyphs.clear();
        for segment in &segments {
            match segment.choice {
                Choice::Glyph(glyph) => glyphs.push(ShapedGlyph {
                    glyph,
                    cluster: segment.range.start as u32,
                    x: 0.0,
                    y: 0.0,
                    advance: self.advance_px(glyph),
                }),
                Choice::Face(face) => {
                    self.shape_segment(face, text, segment.range.clone(), &mut glyphs)
                }
            }
        }
        self.shaping.segments = segments;
        self.shaping.glyphs = glyphs;
    }

    /// Splits `text` into grapheme clusters and picks how to draw each,
    /// merging neighbours that use the same face.
    fn segment(&mut self, text: &str, style: Style, segments: &mut Vec<Segment>) {
        let tokens = text.char_indices().map(|(i, ch)| Token {
            ch,
            offset: i as u32,
            len: ch.len_utf8() as u8,
            info: ch.properties().into(),
            data: 0,
        });
        let mut parser = Parser::new(Script::Latin, tokens);
        let mut cluster = CharCluster::new();
        while parser.next(&mut cluster) {
            let range = cluster.range().to_range();
            let Some(source) = text.get(range.clone()) else {
                continue;
            };
            let choice = self.choose(&mut cluster, source, style);
            if let (Choice::Face(face), Some(last)) = (choice, segments.last_mut())
                && last.choice == Choice::Face(face)
                && last.range.end == range.start
            {
                last.range.end = range.end;
                continue;
            }
            segments.push(Segment { range, choice });
        }
    }

    /// How to draw one grapheme cluster.
    fn choose(&mut self, cluster: &mut CharCluster, source: &str, style: Style) -> Choice {
        let mut chars = source.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            return match self.resolve_char(ch, style) {
                GlyphRef::Font { face, .. } => Choice::Face(face),
                other => Choice::Glyph(other),
            };
        }
        let chain = self.chain(style, emoji::cluster_wants_emoji(source));
        let mut best = None;
        for &face in chain.iter() {
            match cluster.map(|ch| self.face(face).charmap().map(ch)) {
                Status::Complete => return Choice::Face(face),
                Status::Keep => best = Some(face),
                Status::Discard => {}
            }
        }
        if let Some(face) = best {
            return Choice::Face(face);
        }
        // Nothing in the chain has the base character: scan for it.
        let base = cluster
            .chars()
            .iter()
            .find(|c| c.contributes_to_shaping)
            .or(cluster.chars().first())
            .map(|c| c.ch);
        if let Some(face) = base.and_then(|ch| self.scan(ch, style))
            && cluster.map(|ch| self.face(face).charmap().map(ch)) != Status::Discard
        {
            return Choice::Face(face);
        }
        Choice::Glyph(GlyphRef::Tofu)
    }

    /// Shapes `text[range]` with one face, appending glyphs with cluster
    /// offsets relative to the whole `text`.
    fn shape_segment(
        &mut self,
        face_id: FaceId,
        text: &str,
        range: Range<usize>,
        out: &mut Vec<ShapedGlyph>,
    ) {
        let px = self.pixel_size();
        let face = &self.faces[face_id.index()];
        let font: FontRef<'_> = face.font();
        // Proportional text needs the advance of spaces too.
        let space = if self.proportional {
            0
        } else {
            face.space_glyph
        };
        let features = self.spec.features.iter().map(|f| Setting {
            tag: tag_from_bytes(&f.tag),
            value: f.value,
        });
        let mut shaper = self
            .shaping
            .ctx
            .builder(font)
            .script(Script::Latin)
            .size(px)
            .normalized_coords(&face.coords)
            .features(features)
            .build();
        let base = range.start as u32;
        shaper.add_str(&text[range]);
        shaper.shape_with(|cluster| {
            let first = out.len();
            let mut pen = 0.0;
            for g in cluster.glyphs {
                let advance = g.advance;
                let x = pen + g.x;
                pen += advance;
                if g.id == space && space != 0 {
                    continue;
                }
                let glyph = if g.id == 0 {
                    // A missing mark on a drawn base is dropped; a missing
                    // base becomes tofu.
                    if out.len() > first || advance == 0.0 {
                        continue;
                    }
                    GlyphRef::Tofu
                } else {
                    GlyphRef::Font {
                        face: face_id,
                        id: g.id,
                    }
                };
                out.push(ShapedGlyph {
                    glyph,
                    cluster: base + cluster.source.start,
                    x,
                    y: g.y,
                    advance,
                });
            }
        });
    }
}

/// Shaped runs by (text, style), in two generations: a rollover moves the
/// current generation to the previous one and drops the old previous one;
/// hits in the previous generation are promoted.
#[derive(Default)]
struct RunCache {
    current: FastMap<u64, Vec<RunEntry>>,
    previous: FastMap<u64, Vec<RunEntry>>,
    count: usize,
    state: foldhash::fast::FixedState,
}

struct RunEntry {
    style: Style,
    text: Box<str>,
    run: ShapedRun,
}

impl RunCache {
    fn hash(&self, text: &str, style: Style) -> u64 {
        self.state.hash_one((text, style))
    }

    fn get(&mut self, hash: u64, text: &str, style: Style) -> Option<ShapedRun> {
        let matches = |e: &RunEntry| e.style == style && &*e.text == text;
        if let Some(entry) = self
            .current
            .get(&hash)
            .and_then(|b| b.iter().find(|e| matches(e)))
        {
            return Some(entry.run.clone());
        }
        let bucket = self.previous.get_mut(&hash)?;
        let entry = bucket.swap_remove(bucket.iter().position(matches)?);
        let run = entry.run.clone();
        self.push(hash, entry);
        Some(run)
    }

    fn insert(&mut self, hash: u64, text: &str, style: Style, run: ShapedRun) {
        self.push(
            hash,
            RunEntry {
                style,
                text: text.into(),
                run,
            },
        );
    }

    fn push(&mut self, hash: u64, entry: RunEntry) {
        if self.count >= RUN_CACHE_GENERATION {
            self.previous = std::mem::take(&mut self.current);
            self.count = 0;
        }
        self.current.entry(hash).or_default().push(entry);
        self.count += 1;
    }

    fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
        self.count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{FeatureSetting, FontSpec};
    use crate::system::tests::{system, system_index};

    fn clusters(run: &[ShapedGlyph]) -> Vec<u32> {
        run.iter().map(|g| g.cluster).collect()
    }

    #[test]
    fn ascii_run_has_one_glyph_per_cell_without_spaces() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let run = fs.shape_run("ab c", Style::Regular);
        assert_eq!(clusters(&run), [0, 1, 3]);
        for (g, ch) in run.iter().zip(['a', 'b', 'c']) {
            let single = fs.glyph_for_char(ch, Style::Regular);
            assert_eq!(g.glyph, single.glyph);
            assert!(g.x.abs() < 0.01 && g.y.abs() < 0.01);
            assert!((g.advance - fs.metrics().advance).abs() < 0.01);
        }
        assert!(fs.shape_run("", Style::Regular).is_empty());
        assert!(fs.shape_run("   ", Style::Regular).is_empty());
    }

    #[test]
    fn proportional_runs_keep_spaces_and_lay_out_by_advances() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let grid = fs.shape_run("ab c", Style::Regular);
        assert!(!fs.is_proportional());
        fs.set_proportional(true);
        assert!(fs.is_proportional());
        let run = fs.shape_run("ab c", Style::Regular);
        assert!(!std::sync::Arc::ptr_eq(&grid, &run), "the cache is cleared");
        assert_eq!(clusters(&run), [0, 1, 2, 3], "the space is a glyph");
        let width: f32 = run.iter().map(|g| g.advance).sum();
        assert!(width > 0.0);
        assert!(run.iter().all(|g| g.advance > 0.0));
        // Glyph keys change with the mode, so bitmaps never mix.
        let key = fs.glyph_key(run[0].glyph, 1, 1.0);
        fs.set_proportional(false);
        assert_ne!(fs.glyph_key(run[0].glyph, 1, 1.0), key);
    }

    #[test]
    fn proportional_glyphs_are_not_fitted_into_cells() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        fs.set_proportional(true);
        // A fallback glyph (wider than a cell of the primary font) keeps
        // its natural size instead of being shrunk into the cell.
        let run = fs.shape_run("中", Style::Regular);
        let Some(glyph) = run.first() else {
            return;
        };
        if glyph.glyph.face().is_none() || glyph.glyph.face() == Some(fs.primary[0]) {
            return;
        }
        let natural = fs
            .rasterize(glyph.glyph, 1, 1.0)
            .expect("a CJK glyph has pixels");
        fs.set_proportional(false);
        let fitted = fs
            .rasterize(glyph.glyph, 1, 1.0)
            .expect("a CJK glyph has pixels");
        assert!(
            natural.width > fitted.width,
            "{} > {}",
            natural.width,
            fitted.width
        );
    }

    #[test]
    fn runs_are_cached_per_style() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let a = fs.shape_run("hello", Style::Regular);
        let b = fs.shape_run("hello", Style::Regular);
        assert!(std::sync::Arc::ptr_eq(&a, &b));
        let bold = fs.shape_run("hello", Style::Bold);
        assert_eq!(bold[0].glyph.face(), Some(fs.primary[Style::Bold.index()]));
        // A size change invalidates positions.
        fs.set_size(fs.size() * 2.0);
        let c = fs.shape_run("hello", Style::Regular);
        assert!(!std::sync::Arc::ptr_eq(&a, &c));
        assert!(c[0].advance > a[0].advance * 1.9);
    }

    #[test]
    fn run_cache_rolls_over_and_promotes() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let keep = fs.shape_run("keep me", Style::Regular);
        for i in 0..RUN_CACHE_GENERATION {
            fs.shape_run(&format!("{i}"), Style::Regular);
        }
        // Now in the previous generation: still a hit, and promoted.
        assert!(std::sync::Arc::ptr_eq(
            &keep,
            &fs.shape_run("keep me", Style::Regular)
        ));
        for i in 0..RUN_CACHE_GENERATION {
            fs.shape_run(&format!("x{i}"), Style::Regular);
        }
        assert!(std::sync::Arc::ptr_eq(
            &keep,
            &fs.shape_run("keep me", Style::Regular)
        ));
        assert!(
            fs.shaping.cache.current.len() + fs.shaping.cache.previous.len()
                <= 2 * RUN_CACHE_GENERATION + 2
        );
    }

    #[test]
    fn fallback_splits_runs_by_face() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let text = "a中b";
        let run = fs.shape_run(text, Style::Regular);
        assert_eq!(clusters(&run), [0, 1, 4]);
        let primary = fs.primary[0];
        assert_eq!(run[0].glyph.face(), Some(primary));
        assert_eq!(run[2].glyph.face(), Some(primary));
        assert_eq!(run[1].glyph, fs.resolve_char('中', Style::Regular));
    }

    #[test]
    fn combining_marks_stay_in_their_cluster() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        // e + combining acute, then x: the mark must not start a new cell.
        let run = fs.shape_run("e\u{301}x", Style::Regular);
        let last = run.last().unwrap();
        assert_eq!(last.cluster, 3);
        assert!(run[..run.len() - 1].iter().all(|g| g.cluster == 0));
        assert!(run.iter().all(|g| g.glyph != GlyphRef::Tofu));
    }

    #[test]
    fn emoji_sequences_use_the_colour_face() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        let emoji_face = match fs.resolve_char('😀', Style::Regular) {
            GlyphRef::Font { face, .. } if fs.is_color_face(face) => face,
            _ => {
                eprintln!("skipping: no colour emoji font installed");
                return;
            }
        };
        for text in ["❤\u{FE0F}", "👍🏽", "🇵🇱", "👨\u{200D}👩\u{200D}👧"] {
            let run = fs.shape_cluster(text, Style::Bold);
            assert!(!run.is_empty(), "{text:?}");
            assert!(run.iter().all(|g| g.cluster == 0), "{text:?}: {run:?}");
            assert!(
                run.iter().all(|g| g.glyph.face() == Some(emoji_face)),
                "{text:?}: {run:?}"
            );
        }
        // A family sequence the emoji font knows is a single glyph.
        if fs.face_descriptor(emoji_face).unwrap().family == "Apple Color Emoji" {
            assert_eq!(
                fs.shape_cluster("👨\u{200D}👩\u{200D}👧", Style::Regular)
                    .len(),
                1
            );
            assert_eq!(fs.shape_cluster("🇵🇱", Style::Regular).len(), 1);
        }
    }

    #[test]
    fn text_presentation_selector_avoids_the_emoji_face() {
        let Some(mut fs) = system(&FontSpec::default(), 2.0) else {
            return;
        };
        // ❤ with VS15: any face that is not an emoji face, if one has it.
        let plain = fs.resolve_char('❤', Style::Regular);
        let run = fs.shape_cluster("❤\u{FE0E}", Style::Regular);
        if let Some(face) = plain.face()
            && !fs.is_color_face(face)
        {
            assert_eq!(run[0].glyph.face(), Some(face));
        }
    }

    #[test]
    fn missing_characters_become_tofu_in_runs() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let run = fs.shape_run("a\u{0378}b", Style::Regular);
        assert_eq!(clusters(&run), [0, 1, 3]);
        assert_eq!(run[1].glyph, GlyphRef::Tofu);
        assert_eq!(run[1].advance, fs.metrics().cell_width as f32);
    }

    #[test]
    fn hostile_input_does_not_panic() {
        let Some(mut fs) = system(&FontSpec::default(), 1.0) else {
            return;
        };
        let zalgo: String = std::iter::once('a')
            .chain(std::iter::repeat_n('\u{301}', 200))
            .collect();
        for text in [
            zalgo.as_str(),
            "\u{200D}\u{200D}\u{FE0F}",
            "\u{FE0F}",
            "\0\x07\x1b[31m\t\r\n",
            "\u{10FFFF}\u{E0001}\u{1F3FB}",
            "\u{301}",
        ] {
            let run = fs.shape_run(text, Style::Italic);
            assert!(run.iter().all(|g| (g.cluster as usize) < text.len().max(1)));
        }
        let long = "->".repeat(10_000);
        assert_eq!(fs.shape_run(&long, Style::Regular).len(), 20_000);
    }

    /// A family with programming ligatures, if one is installed.
    fn ligature_family() -> Option<&'static str> {
        let index = system_index();
        [
            "JetBrains Mono",
            "Fira Code",
            "Cascadia Code",
            "CaskaydiaCove Nerd Font",
            "Iosevka",
            "Iosevka Nerd Font",
            "Victor Mono",
        ]
        .into_iter()
        .find(|f| index.has_family(f))
    }

    #[test]
    fn ligatures_can_be_turned_off() {
        let Some(family) = ligature_family() else {
            eprintln!("skipping: no ligature font installed");
            return;
        };
        let spec = FontSpec {
            family: Some(family.into()),
            ..FontSpec::default()
        };
        let mut fs = system(&spec, 2.0).unwrap();
        let text = "a->b!=c";
        let plain: Vec<GlyphRef> = text
            .chars()
            .map(|ch| fs.glyph_for_char(ch, Style::Regular).glyph)
            .collect();
        let liga = fs.shape_run(text, Style::Regular);
        let liga_glyphs: Vec<GlyphRef> = liga.iter().map(|g| g.glyph).collect();
        assert_ne!(liga_glyphs, plain, "{family} should form ligatures");
        // Whatever the ligature mechanism (one glyph or contextual
        // alternates), clusters stay within the text and in order.
        assert!(liga.windows(2).all(|w| w[0].cluster <= w[1].cluster));

        let off = FontSpec {
            features: vec![
                FeatureSetting::parse("-calt").unwrap(),
                FeatureSetting::parse("-liga").unwrap(),
            ],
            ..spec
        };
        fs.reconfigure(&off).unwrap();
        let run = fs.shape_run(text, Style::Regular);
        let glyphs: Vec<GlyphRef> = run.iter().map(|g| g.glyph).collect();
        assert_eq!(glyphs, plain, "{family} with ligatures disabled");
        assert_eq!(clusters(&run), [0, 1, 2, 3, 4, 5, 6]);
    }
}
