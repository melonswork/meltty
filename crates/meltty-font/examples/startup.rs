//! Measures what font setup costs at window startup.
//!
//! ```text
//! cargo run --release -p meltty-font --example startup [-- --family NAME]
//! ```
//!
//! Prints the time of a plain fontdb system scan (the baseline), of
//! meltty's discovery with and without its on-disk face index, of building
//! a font system and of the first glyph lookups, fallbacks and coverage
//! scan. The on-disk index used here lives in a temporary directory, so the
//! user's cache is not touched.

use std::sync::Arc;
use std::time::{Duration, Instant};

use meltty_font::{DiscoveryOptions, FontIndex, FontSpec, FontSystem, INDEX_FILE_NAME, Style};

/// Runs `f` `runs` times and returns its result and the fastest time.
fn best_of<T>(runs: u32, mut f: impl FnMut() -> T) -> (T, Duration) {
    let mut best = Duration::MAX;
    let mut out = None;
    for _ in 0..runs.max(1) {
        let start = Instant::now();
        let value = f();
        best = best.min(start.elapsed());
        out = Some(value);
    }
    (out.expect("at least one run"), best)
}

fn main() -> Result<(), String> {
    let mut spec = FontSpec::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--family" => spec.family = Some(args.next().ok_or("--family needs a value")?),
            _ => return Err(format!("unexpected argument {arg:?}")),
        }
    }

    let (db, fontdb_scan) = best_of(3, || {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    });
    println!(
        "fontdb load_system_fonts:         {fontdb_scan:>9.1?}  ({} faces)",
        db.len()
    );
    drop(db);

    let dir = std::env::temp_dir().join(format!("meltty-font-startup-{}", std::process::id()));
    let options = DiscoveryOptions {
        index_path: Some(dir.join(INDEX_FILE_NAME)),
        ..DiscoveryOptions::for_spec(&spec)
    };
    let (scanned, full_scan) = best_of(3, || {
        let _ = std::fs::remove_dir_all(&dir);
        FontIndex::load(&options)
    });
    assert!(!scanned.stats().from_cache);
    println!(
        "meltty discovery, full scan:      {full_scan:>9.1?}  ({} faces, {} files, {} paths watched)",
        scanned.len(),
        scanned.stats().files_parsed,
        scanned.stats().watched
    );
    let (index, cached) = best_of(5, || FontIndex::load(&options));
    assert!(index.stats().from_cache, "the index was just written");
    println!(
        "meltty discovery, on-disk index:  {cached:>9.1?}  ({} faces)",
        index.len()
    );
    let _ = std::fs::remove_dir_all(&dir);

    let index = Arc::new(index);
    let (fs, build) = best_of(5, || FontSystem::with_index(index.clone(), &spec, 2.0));
    let mut fs = fs.map_err(|e| e.to_string())?;
    println!(
        "FontSystem (4 styles + metrics):  {build:>9.1?}  ({})",
        fs.style_face(Style::Regular).face.family
    );

    let start = Instant::now();
    for ch in ' '..='~' {
        let g = fs.glyph_for_char(ch, Style::Regular);
        let _ = fs.rasterize(g.glyph, 1, 1.0);
    }
    println!(
        "first ASCII lookups + rasters:    {:>9.1?}",
        start.elapsed()
    );
    let start = Instant::now();
    for ch in ' '..='~' {
        let _ = fs.glyph_for_char(ch, Style::Regular);
    }
    println!(
        "cached ASCII lookups (95):        {:>9.1?}",
        start.elapsed()
    );

    let cases = [
        ("first box drawing", '┼'),
        ("first CJK fallback", '中'),
        ("first emoji fallback", '😀'),
        ("first symbol fallback", '∀'),
        ("coverage scan (miss, cold)", '\u{0378}'),
        ("coverage scan (miss, warm)", '\u{0379}'),
    ];
    for (what, ch) in cases {
        let start = Instant::now();
        let glyph = fs.resolve_char(ch, Style::Regular);
        let elapsed = start.elapsed();
        let face = glyph
            .face()
            .and_then(|f| fs.face_descriptor(f))
            .map_or_else(|| format!("{glyph:?}"), |d| d.family.clone());
        println!("{what:<33} {elapsed:>9.1?}  (U+{:04X} → {face})", ch as u32);
    }

    let mut prepared =
        FontSystem::with_index(index.clone(), &spec, 2.0).map_err(|e| e.to_string())?;
    let start = Instant::now();
    prepared.prepare_fallback_scan();
    let spawn = start.elapsed();
    // Give the background thread time, as the first frames would, and
    // build the fallback chain as the first fallback character does.
    std::thread::sleep(Duration::from_millis(300));
    prepared.resolve_char('中', Style::Regular);
    let start = Instant::now();
    let glyph = prepared.resolve_char('\u{0378}', Style::Regular);
    println!(
        "coverage scan prepared in background: {:>9.1?}  (U+0378 → {glyph:?}; starting it took {spawn:.1?})",
        start.elapsed()
    );

    let line = "fn main() { println!(\"hello, world\"); } // 中文 😀 -> => !=";
    let (_, first) = best_of(1, || fs.shape_run(line, Style::Regular));
    let (_, cached) = best_of(5, || fs.shape_run(line, Style::Regular));
    println!("shape a 60-cell line:             {first:>9.1?}  (cached {cached:.1?})");
    Ok(())
}
