//! Images out of a pane, for the context menu's Copy Image, Save Image
//! As… and Open in Default Viewer: an image as the terminal shows it
//! (kitty graphics, iTerm2 or sixel, its current frame) encoded as PNG.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::timestamps::{Labeler, TimeFormat};

/// How long images written for the default viewer are kept.
const VIEWER_FILE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// `width × height` straight RGBA pixels as a PNG file's bytes; `None`
/// when the sizes do not match.
pub fn png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba.len() != expected || width == 0 || height == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(out)
}

/// A file name for an image saved at `now` (seconds since the Unix
/// epoch): `meltty image 2026-12-16 at 15.30.12.png`.
pub fn file_name(now: u32) -> String {
    let mut labeler = Labeler::default();
    labeler.start(now);
    let format = TimeFormat::new(Some("%Y-%m-%d at %H.%M.%S"));
    match labeler.label(now, &format) {
        Some(time) => format!("meltty image {time}.png"),
        None => format!("meltty image {now}.png"),
    }
}

/// A path for `name` in `dir` that does not exist yet: `name`, else
/// `name 2`, `name 3` … before the extension.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    if !path.exists() {
        return path;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (2..1000)
        .map(|n| {
            if ext.is_empty() {
                dir.join(format!("{stem} {n}"))
            } else {
                dir.join(format!("{stem} {n}.{ext}"))
            }
        })
        .find(|p| !p.exists())
        .unwrap_or(path)
}

/// Write `png` to `images/` in `cache` for the default viewer, removing
/// what earlier calls left there more than a day ago.
pub fn viewer_file(cache: &Path, name: &str, png: &[u8]) -> io::Result<PathBuf> {
    let dir = cache.join("images");
    std::fs::create_dir_all(&dir)?;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| now.duration_since(t).unwrap_or_default() > VIEWER_FILE_AGE);
            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let path = free_path(&dir, name);
    std::fs::write(&path, png)?;
    Ok(path)
}

/// Where Save Image As… puts images on Linux, which has no save dialog
/// without a toolkit: the pictures directory (`XDG_PICTURES_DIR`, from
/// the environment or `user-dirs.dirs` in `config`), else `~/Pictures`,
/// `~/Downloads` or home, whichever exists first.
pub fn save_dir(home: &Path, config: Option<&Path>, env: Option<&str>) -> PathBuf {
    let from_dirs = config
        .and_then(|c| std::fs::read_to_string(c.join("user-dirs.dirs")).ok())
        .and_then(|text| pictures_in_user_dirs(&text, home));
    env.map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .into_iter()
        .chain(from_dirs)
        .chain([home.join("Pictures"), home.join("Downloads")])
        .find(|p| p.is_dir())
        .unwrap_or_else(|| home.to_path_buf())
}

/// `XDG_PICTURES_DIR="$HOME/Pictures"` in a `user-dirs.dirs` file.
fn pictures_in_user_dirs(text: &str, home: &Path) -> Option<PathBuf> {
    let line = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("XDG_PICTURES_DIR="))?;
    let value = line.trim().trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pngs_decode_to_the_same_pixels() {
        let rgba = [255u8, 0, 0, 255, 0, 255, 0, 128];
        let bytes = png(2, 1, &rgba).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(&buf[..8], &rgba);
        assert_eq!(png(2, 2, &rgba), None, "too few pixels");
        assert_eq!(png(0, 0, &[]), None);
    }

    #[test]
    fn names_do_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(free_path(dir.path(), "a.png"), dir.path().join("a.png"));
        std::fs::write(dir.path().join("a.png"), "x").unwrap();
        assert_eq!(free_path(dir.path(), "a.png"), dir.path().join("a 2.png"));
        assert!(file_name(1_765_897_812).starts_with("meltty image 20"));
        assert!(file_name(1_765_897_812).ends_with(".png"));
    }

    #[test]
    fn viewer_files_go_to_the_cache() {
        let cache = tempfile::tempdir().unwrap();
        let path = viewer_file(cache.path(), "x.png", b"png").unwrap();
        assert_eq!(path, cache.path().join("images/x.png"));
        assert_eq!(std::fs::read(&path).unwrap(), b"png");
        let again = viewer_file(cache.path(), "x.png", b"png").unwrap();
        assert_eq!(again, cache.path().join("images/x 2.png"));
    }

    #[test]
    fn the_pictures_directory() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        assert_eq!(save_dir(h, None, None), h);
        std::fs::create_dir(h.join("Downloads")).unwrap();
        assert_eq!(save_dir(h, None, None), h.join("Downloads"));
        std::fs::create_dir(h.join("Pictures")).unwrap();
        assert_eq!(save_dir(h, None, None), h.join("Pictures"));
        std::fs::create_dir(h.join("Bilder")).unwrap();
        let config = h.join(".config");
        std::fs::create_dir(&config).unwrap();
        std::fs::write(
            config.join("user-dirs.dirs"),
            "# x\nXDG_PICTURES_DIR=\"$HOME/Bilder\"\n",
        )
        .unwrap();
        assert_eq!(save_dir(h, Some(&config), None), h.join("Bilder"));
        let env = h.join("Downloads");
        assert_eq!(save_dir(h, Some(&config), env.to_str()), env);
        assert_eq!(
            save_dir(h, Some(&config), Some("relative")),
            h.join("Bilder")
        );
    }
}
