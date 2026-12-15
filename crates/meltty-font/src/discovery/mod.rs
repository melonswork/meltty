//! Font discovery: which faces are installed, and where.
//!
//! A full scan parses the name/OS2 tables of every font file under the
//! system font directories (~1100 faces, ~17 ms with a warm disk cache and
//! ~260 ms cold on an M1 Max). To keep window startup fast the result is
//! stored in an on-disk index (see [`index_file`]) keyed by the modification
//! times of every scanned directory; while those are unchanged, loading the
//! index costs about a millisecond and no font file is touched.

mod index_file;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fontdb::{Database, FaceInfo, Family, Language, Query, Source, Stretch, Weight};

use crate::face::DataCache;
use crate::platform;
use crate::spec::{FontSpec, Style};
use index_file::{FaceRecord, IndexFile, Stamp};

/// File name of the face index inside [`cache_dir`](crate::cache_dir).
pub const INDEX_FILE_NAME: &str = "font-index-v1.tsv";

/// Directory nesting below a font root that is still scanned.
const MAX_DEPTH: usize = 16;

/// Where to look for fonts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryOptions {
    /// Scan the system font directories.
    pub system_fonts: bool,
    /// Extra directories to scan recursively (e.g. `FontSpec::font_dirs`).
    pub font_dirs: Vec<PathBuf>,
    /// Individual font files to load. They are always parsed directly and
    /// never stored in the index.
    pub font_files: Vec<PathBuf>,
    /// Location of the on-disk face index; `None` disables it.
    pub index_path: Option<PathBuf>,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            system_fonts: true,
            font_dirs: Vec::new(),
            font_files: Vec::new(),
            index_path: platform::cache_dir().map(|d| d.join(INDEX_FILE_NAME)),
        }
    }
}

impl DiscoveryOptions {
    /// System fonts plus the spec's extra font directories, with the
    /// default index location.
    pub fn for_spec(spec: &FontSpec) -> Self {
        Self {
            font_dirs: spec.font_dirs.clone(),
            ..Self::default()
        }
    }

    /// Only the given font files: no system fonts, no index. Useful for
    /// tests and reproducible rendering.
    pub fn files_only(files: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            system_fonts: false,
            font_dirs: Vec::new(),
            font_files: files.into_iter().collect(),
            index_path: None,
        }
    }
}

/// How the index was built, for logging and startup measurements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexStats {
    /// Number of faces known.
    pub faces: usize,
    /// Number of font files parsed (0 when loaded from the on-disk index).
    pub files_parsed: usize,
    /// Directories and config files whose modification time is tracked.
    pub watched: usize,
    /// Whether the on-disk index was valid and used.
    pub from_cache: bool,
    /// Wall time spent.
    pub elapsed: Duration,
}

/// All installed font faces, searchable by family name.
///
/// Cheap to share: wrap it in an `Arc` and hand it to every
/// [`FontSystem`](crate::FontSystem) of the process.
pub struct FontIndex {
    db: Database,
    /// Lower-cased family name → name as stored in the database.
    families: HashMap<String, String>,
    monospace: Vec<String>,
    stats: IndexStats,
}

impl std::fmt::Debug for FontIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontIndex")
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl FontIndex {
    /// Discovers fonts. Uses the on-disk index when it is still valid,
    /// otherwise scans the font directories and rewrites the index. Never
    /// fails: unreadable directories and broken font files are skipped.
    pub fn load(options: &DiscoveryOptions) -> FontIndex {
        let start = Instant::now();
        let mut db = Database::new();
        let mut monospace = Vec::new();
        let mut files_parsed = 0;
        let mut watched = 0;
        let mut from_cache = false;

        let roots = requested_roots(options);
        if !roots.is_empty() {
            let key = request_key(&roots);
            let cached = options
                .index_path
                .as_deref()
                .and_then(|path| read_index(path, &key));
            let index = match cached {
                Some(index) => {
                    from_cache = true;
                    index
                }
                None => {
                    let (index, parsed) = scan(&roots, options.system_fonts, key);
                    files_parsed = parsed;
                    if let Some(path) = &options.index_path {
                        write_index(path, &index);
                    }
                    index
                }
            };
            watched = index.watched.len();
            monospace = index.monospace;
            for face in index.faces {
                db.push_face_info(face_info(face));
            }
        }
        for file in &options.font_files {
            match db.load_font_file(file) {
                Ok(()) => files_parsed += 1,
                Err(e) => log::warn!("font: cannot load {}: {e}", file.display()),
            }
        }

        let mut families = HashMap::new();
        for face in db.faces() {
            for (name, _) in &face.families {
                families
                    .entry(name.to_lowercase())
                    .or_insert_with(|| name.clone());
            }
        }
        let stats = IndexStats {
            faces: db.len(),
            files_parsed,
            watched,
            from_cache,
            elapsed: start.elapsed(),
        };
        log::debug!(
            "font: {} faces ({}, {} files parsed) in {:.1?}",
            stats.faces,
            if from_cache { "index" } else { "scan" },
            stats.files_parsed,
            stats.elapsed
        );
        FontIndex {
            db,
            families,
            monospace,
            stats,
        }
    }

    /// How this index was built.
    pub fn stats(&self) -> &IndexStats {
        &self.stats
    }

    /// Number of faces.
    pub fn len(&self) -> usize {
        self.db.len()
    }

    /// Whether no font was found at all.
    pub fn is_empty(&self) -> bool {
        self.db.is_empty()
    }

    /// All family names, sorted, without hidden system families (those
    /// starting with a dot on macOS).
    pub fn families(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .families
            .values()
            .map(String::as_str)
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort_unstable_by_key(|n| n.to_lowercase());
        names
    }

    /// The families whose regular face is fixed-pitch, sorted like
    /// [`families`] (hidden system families left out): the fonts made for
    /// a terminal. Faces that do not declare themselves fixed-pitch (many
    /// do not, Monaco for one) are measured: their `i`, `M`, `W`, `0` and
    /// `.` must be equally wide.
    ///
    /// Measuring maps the font files and reads their metrics: tens of
    /// milliseconds for a few hundred families. Call it once and keep the
    /// result.
    ///
    /// [`families`]: FontIndex::families
    pub fn monospace_families(&self) -> Vec<&str> {
        let mut files = DataCache::default();
        self.families()
            .into_iter()
            .filter(|name| !platform::is_placeholder_family(name))
            .filter(|name| {
                self.query(name, 400, false)
                    .is_some_and(|face| face.monospaced || measures_fixed_pitch(&mut files, face))
            })
            .collect()
    }

    /// The installed family for user interface text: the platform's
    /// interface font (San Francisco on macOS; Inter, Cantarell, Noto Sans
    /// … on Linux), as the fonts name it. `None` when none is installed.
    pub fn ui_family(&self) -> Option<&str> {
        platform::ui_families()
            .iter()
            .find_map(|family| self.canonical_family(family))
    }

    /// Whether a family with this name (case-insensitive) is installed.
    pub fn has_family(&self, name: &str) -> bool {
        self.canonical_family(name).is_some()
    }

    /// The families fontconfig prefers for `monospace` (Linux only).
    pub fn monospace_aliases(&self) -> &[String] {
        &self.monospace
    }

    #[cfg(test)]
    pub(crate) fn set_monospace_aliases(&mut self, families: Vec<String>) {
        self.monospace = families;
    }

    /// The family name as stored in the fonts, for a case-insensitive name.
    pub(crate) fn canonical_family(&self, name: &str) -> Option<&str> {
        self.families
            .get(&name.trim().to_lowercase())
            .map(String::as_str)
    }

    /// The best face of a family for a weight and slant, CSS style.
    pub(crate) fn query(&self, family: &str, weight: u16, italic: bool) -> Option<&FaceInfo> {
        let name = self.canonical_family(family)?;
        let families = [Family::Name(name)];
        let id = self.db.query(&Query {
            families: &families,
            weight: Weight(weight),
            stretch: Stretch::Normal,
            style: if italic {
                fontdb::Style::Italic
            } else {
                fontdb::Style::Normal
            },
        })?;
        self.db.face(id)
    }

    /// Every face, in discovery order.
    pub(crate) fn faces(&self) -> impl Iterator<Item = &FaceInfo> {
        self.db.faces()
    }

    /// The face that would be used for a family and style, if the family
    /// is installed. The face may not really be bold or italic; the font
    /// system synthesizes what is missing.
    pub fn find(&self, family: &str, style: Style) -> Option<FaceDescriptor> {
        let weight = if style.is_bold() { 700 } else { 400 };
        self.query(family, weight, style.is_italic())
            .and_then(FaceDescriptor::new)
    }
}

/// Whether the face's common Latin characters are all equally wide.
fn measures_fixed_pitch(files: &mut DataCache, face: &FaceInfo) -> bool {
    let Source::File(path) = &face.source else {
        return false;
    };
    let Some(data) = files.get(path) else {
        return false;
    };
    let Some(font) = swash::FontRef::from_index(&data, face.index as usize) else {
        return false;
    };
    let charmap = font.charmap();
    let metrics = font.glyph_metrics(&[]);
    let mut widths = ['i', 'M', 'W', '0', '.']
        .into_iter()
        .map(|ch| match charmap.map(ch) {
            0 => None,
            glyph => Some(metrics.advance_width(glyph)),
        });
    let Some(Some(first)) = widths.next() else {
        return false;
    };
    first > 0.0 && widths.all(|w| w.is_some_and(|w| (w - first).abs() <= first * 0.01))
}

/// A face found by discovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaceDescriptor {
    /// Primary family name.
    pub family: String,
    /// PostScript name, e.g. `Menlo-BoldItalic`.
    pub postscript_name: String,
    /// The font file.
    pub path: PathBuf,
    /// Index of the face in a font collection (`.ttc`), else 0.
    pub index: u32,
    /// CSS weight (400 regular, 700 bold).
    pub weight: u16,
    /// Italic or oblique.
    pub italic: bool,
    /// The face declares itself fixed-pitch.
    pub monospaced: bool,
}

impl FaceDescriptor {
    pub(crate) fn new(info: &FaceInfo) -> Option<Self> {
        let Source::File(path) = &info.source else {
            return None;
        };
        Some(Self {
            family: info.families.first()?.0.clone(),
            postscript_name: info.post_script_name.clone(),
            path: path.clone(),
            index: info.index,
            weight: info.weight.0,
            italic: info.style != fontdb::Style::Normal,
            monospaced: info.monospaced,
        })
    }
}

/// The font roots for these options, in scan order.
fn requested_roots(options: &DiscoveryOptions) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if options.system_fonts {
        roots.extend(platform::font_roots());
    }
    roots.extend(options.font_dirs.iter().cloned());
    roots
}

/// Identifies the set of requested roots, so a config change (another
/// `font_dirs`) invalidates the index.
fn request_key(roots: &[PathBuf]) -> String {
    let parts: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
    parts.join("\u{1f}")
}

fn read_index(path: &Path, key: &str) -> Option<IndexFile> {
    let data = std::fs::read(path).ok()?;
    let Some(index) = IndexFile::parse(&data) else {
        log::debug!("font: ignoring unreadable index {}", path.display());
        return None;
    };
    if index.key != key {
        log::debug!("font: index is for other font directories, rescanning");
        return None;
    }
    if !index.is_fresh() {
        log::debug!("font: font directories changed, rescanning");
        return None;
    }
    Some(index)
}

fn write_index(path: &Path, index: &IndexFile) {
    let result = (|| -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Write to a unique temporary name and rename over the old index so
        // concurrent meltty processes never read a half-written file.
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".{}.tmp", std::process::id()));
        std::fs::write(&tmp, index.serialize())?;
        std::fs::rename(&tmp, path)
    })();
    match result {
        Ok(()) => log::debug!("font: wrote index {}", path.display()),
        Err(e) => log::debug!("font: cannot write index {}: {e}", path.display()),
    }
}

/// Scans the roots and returns the index contents and the number of font
/// files parsed.
fn scan(roots: &[PathBuf], system_fonts: bool, key: String) -> (IndexFile, usize) {
    let mut walk = Walk::default();
    let mut monospace = Vec::new();
    let mut all_roots = roots.to_vec();
    if system_fonts {
        let config = platform::system_font_config();
        for file in config.files {
            let stamp = index_file::stamp(&file);
            walk.watched.push((file, stamp));
        }
        all_roots.extend(config.dirs);
        monospace = config.monospace;
    }
    for root in &all_roots {
        walk.visit(root, 0);
    }

    let mut db = Database::new();
    let mut parsed = 0;
    for file in &walk.files {
        match db.load_font_file(file) {
            Ok(()) => parsed += 1,
            Err(e) => log::debug!("font: cannot read {}: {e}", file.display()),
        }
    }
    let faces = db.faces().filter_map(face_record).collect();
    let index = IndexFile {
        key,
        watched: walk.watched,
        monospace,
        faces,
    };
    (index, parsed)
}

#[derive(Default)]
struct Walk {
    watched: Vec<(PathBuf, Stamp)>,
    files: Vec<PathBuf>,
    seen_dirs: HashSet<PathBuf>,
    seen_files: HashSet<PathBuf>,
}

impl Walk {
    fn visit(&mut self, dir: &Path, depth: usize) {
        let stamp = index_file::stamp(dir);
        let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
        if !self.seen_dirs.insert(canonical) {
            return;
        }
        // Missing roots are watched too, so creating one triggers a rescan.
        self.watched.push((dir.to_owned(), stamp));
        if stamp.is_none() || depth > MAX_DEPTH {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let Ok(mut file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                match std::fs::metadata(&path) {
                    Ok(meta) => file_type = meta.file_type(),
                    Err(_) => continue,
                }
            }
            if file_type.is_dir() {
                self.visit(&path, depth + 1);
            } else if file_type.is_file() && is_font_file(&path) {
                let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                if self.seen_files.insert(canonical) {
                    self.files.push(path);
                }
            }
        }
    }
}

fn is_font_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["ttf", "otf", "ttc", "otc"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

fn face_record(face: &FaceInfo) -> Option<FaceRecord> {
    let Source::File(path) = &face.source else {
        return None;
    };
    Some(FaceRecord {
        path: path.clone(),
        index: face.index,
        style: match face.style {
            fontdb::Style::Normal => b'n',
            fontdb::Style::Italic => b'i',
            fontdb::Style::Oblique => b'o',
        },
        weight: face.weight.0,
        stretch: face.stretch.to_number(),
        monospaced: face.monospaced,
        post_script_name: face.post_script_name.clone(),
        families: face.families.iter().map(|(name, _)| name.clone()).collect(),
    })
}

fn face_info(record: FaceRecord) -> FaceInfo {
    FaceInfo {
        id: fontdb::ID::dummy(),
        source: Source::File(record.path),
        index: record.index,
        families: record
            .families
            .into_iter()
            .map(|name| (name, Language::English_UnitedStates))
            .collect(),
        post_script_name: record.post_script_name,
        style: match record.style {
            b'i' => fontdb::Style::Italic,
            b'o' => fontdb::Style::Oblique,
            _ => fontdb::Style::Normal,
        },
        weight: Weight(record.weight),
        stretch: match record.stretch {
            1 => Stretch::UltraCondensed,
            2 => Stretch::ExtraCondensed,
            3 => Stretch::Condensed,
            4 => Stretch::SemiCondensed,
            6 => Stretch::SemiExpanded,
            7 => Stretch::Expanded,
            8 => Stretch::ExtraExpanded,
            9 => Stretch::UltraExpanded,
            _ => Stretch::Normal,
        },
        monospaced: record.monospaced,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A temporary directory removed on drop.
    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub(crate) fn new(tag: &str) -> TempDir {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "meltty-font-{tag}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Some small single-face font installed on this machine, if any.
    pub(crate) fn some_small_font() -> Option<PathBuf> {
        let candidates = [
            "/System/Library/Fonts/Monaco.ttf",
            "/System/Library/Fonts/Geneva.ttf",
            "/System/Library/Fonts/Keyboard.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
            "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
            "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        ];
        candidates.iter().map(PathBuf::from).find(|p| p.is_file())
    }

    fn options(dir: &Path, index: &Path) -> DiscoveryOptions {
        DiscoveryOptions {
            system_fonts: false,
            font_dirs: vec![dir.to_owned()],
            font_files: Vec::new(),
            index_path: Some(index.to_owned()),
        }
    }

    #[test]
    fn index_is_written_reused_and_invalidated() {
        let Some(font) = some_small_font() else {
            eprintln!("skipping: no small system font found");
            return;
        };
        let tmp = TempDir::new("index");
        let fonts = tmp.0.join("fonts");
        let nested = fonts.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::copy(&font, nested.join("a.ttf")).unwrap();
        let index_path = tmp.0.join("cache").join(INDEX_FILE_NAME);
        let opts = options(&fonts, &index_path);

        let first = FontIndex::load(&opts);
        assert!(!first.stats().from_cache);
        assert_eq!(first.stats().files_parsed, 1);
        assert!(!first.is_empty());
        assert!(index_path.is_file());

        let second = FontIndex::load(&opts);
        assert!(second.stats().from_cache);
        assert_eq!(second.stats().files_parsed, 0);
        assert_eq!(second.len(), first.len());
        assert_eq!(second.families(), first.families());

        // Adding a file to a nested directory changes that directory's
        // mtime and invalidates the index.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::copy(&font, nested.join("b.ttf")).unwrap();
        let third = FontIndex::load(&opts);
        assert!(!third.stats().from_cache);
        // Same file content twice is two files but deduplicated faces are
        // not required; it must at least not lose faces.
        assert!(third.len() >= first.len());

        // Other font directories do not reuse this index.
        let other = options(&nested, &index_path);
        assert!(!FontIndex::load(&other).stats().from_cache);
    }

    #[test]
    fn corrupt_index_triggers_rescan() {
        let Some(font) = some_small_font() else {
            eprintln!("skipping: no small system font found");
            return;
        };
        let tmp = TempDir::new("corrupt");
        let fonts = tmp.0.join("fonts");
        std::fs::create_dir_all(&fonts).unwrap();
        std::fs::copy(&font, fonts.join("a.ttf")).unwrap();
        let index_path = tmp.0.join(INDEX_FILE_NAME);
        std::fs::write(
            &index_path,
            b"meltty-font-index\t2\nK\tgarbage\tF\n\xff\xfe",
        )
        .unwrap();
        let index = FontIndex::load(&options(&fonts, &index_path));
        assert!(!index.stats().from_cache);
        assert!(!index.is_empty());
        assert!(
            FontIndex::load(&options(&fonts, &index_path))
                .stats()
                .from_cache
        );
    }

    #[test]
    fn family_lookup_is_case_insensitive() {
        let Some(font) = some_small_font() else {
            eprintln!("skipping: no small system font found");
            return;
        };
        let index = FontIndex::load(&DiscoveryOptions::files_only([font.clone()]));
        let family = index.families()[0].to_owned();
        assert!(index.has_family(&family.to_uppercase()));
        assert!(index.has_family(&format!("  {}  ", family.to_lowercase())));
        let face = index.find(&family.to_lowercase(), Style::Regular).unwrap();
        assert_eq!(face.family, family);
        assert_eq!(face.path, font);
        assert!(!index.has_family("No Such Family 1234"));
    }

    /// A proportional font installed on this machine, if any.
    fn some_proportional_font() -> Option<PathBuf> {
        [
            "/System/Library/Fonts/Geneva.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
        ]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
    }

    #[test]
    fn monospace_families_leave_proportional_fonts_out() {
        let (Some(mono), Some(sans)) = (some_small_font(), some_proportional_font()) else {
            eprintln!("skipping: no monospace and proportional system fonts found");
            return;
        };
        let index = FontIndex::load(&DiscoveryOptions::files_only([mono, sans]));
        let all = index.families();
        let mono = index.monospace_families();
        assert_eq!(all.len(), 2, "{all:?}");
        assert_eq!(mono.len(), 1, "{mono:?}");
        assert!(all.contains(&mono[0]));
    }

    #[test]
    fn ui_family_is_an_installed_interface_font() {
        let index = FontIndex::load(&DiscoveryOptions::files_only([]));
        assert_eq!(index.ui_family(), None, "no fonts, no interface font");
        let Some(sans) = some_proportional_font() else {
            return;
        };
        let index = FontIndex::load(&DiscoveryOptions::files_only([sans]));
        if let Some(family) = index.ui_family() {
            assert!(index.has_family(family));
            assert!(
                platform::ui_families()
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(family))
            );
        }
    }

    #[test]
    fn missing_directories_are_harmless() {
        let tmp = TempDir::new("missing");
        let opts = options(&tmp.0.join("nope"), &tmp.0.join(INDEX_FILE_NAME));
        let index = FontIndex::load(&opts);
        assert!(index.is_empty());
        assert!(FontIndex::load(&opts).stats().from_cache);
        // Creating the directory invalidates the index.
        std::fs::create_dir_all(tmp.0.join("nope")).unwrap();
        assert!(!FontIndex::load(&opts).stats().from_cache);
    }

    #[test]
    fn font_file_extensions() {
        for ok in ["a.ttf", "b.OTF", "c.ttc", "d.Otc"] {
            assert!(is_font_file(Path::new(ok)), "{ok}");
        }
        for bad in ["a.txt", "b", "c.ttf.bak", "d.woff2", ".ttf"] {
            assert!(!is_font_file(Path::new(bad)), "{bad}");
        }
    }
}
