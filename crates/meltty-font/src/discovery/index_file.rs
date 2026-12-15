//! The on-disk face index: a tab-separated text file listing every face
//! found by the last full scan, plus the modification times of every
//! directory (and fontconfig file) that scan looked at.
//!
//! ```text
//! meltty-font-index<TAB>2
//! K<TAB><request key>                       roots + extra dirs requested
//! W<TAB><secs><TAB><nanos><TAB><path>       watched path ("-" if missing)
//! M<TAB><family>                            fontconfig monospace alias
//! F<TAB><index><TAB><style><TAB><weight><TAB><stretch><TAB><mono><TAB><path><TAB><postscript><TAB><family>...
//! ```
//!
//! Fields escape `\`, tab and newline as `\\`, `\t` and `\n`. Any parse
//! error makes the whole index invalid, which just triggers a rescan.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Header line; the version changes when what an index holds changes (2:
/// the monospace families include those of fontconfig `<match>` rules).
const MAGIC: &[u8] = b"meltty-font-index\t2";

/// A modification time, or `None` for a path that does not exist.
pub(crate) type Stamp = Option<(u64, u32)>;

/// Reads the modification time of `path`.
pub(crate) fn stamp(path: &Path) -> Stamp {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let d = modified.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Some((d.as_secs(), d.subsec_nanos()))
}

/// One face, as stored in the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FaceRecord {
    pub path: PathBuf,
    pub index: u32,
    /// `b'n'` normal, `b'i'` italic, `b'o'` oblique.
    pub style: u8,
    pub weight: u16,
    /// 1 (ultra condensed) ..= 9 (ultra expanded).
    pub stretch: u16,
    pub monospaced: bool,
    pub post_script_name: String,
    pub families: Vec<String>,
}

/// Contents of an index file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IndexFile {
    pub key: String,
    pub watched: Vec<(PathBuf, Stamp)>,
    pub monospace: Vec<String>,
    pub faces: Vec<FaceRecord>,
}

impl IndexFile {
    /// Whether every watched path still has the recorded modification time.
    pub fn is_fresh(&self) -> bool {
        self.watched
            .iter()
            .all(|(path, recorded)| stamp(path) == *recorded)
    }

    pub fn serialize(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.faces.len() * 128);
        out.extend_from_slice(MAGIC);
        out.push(b'\n');
        line(&mut out, b"K", &[self.key.as_bytes()]);
        for (path, stamp) in &self.watched {
            let (secs, nanos) = match stamp {
                Some((s, n)) => (s.to_string(), n.to_string()),
                None => ("-".to_owned(), "-".to_owned()),
            };
            line(
                &mut out,
                b"W",
                &[secs.as_bytes(), nanos.as_bytes(), &path_bytes(path)],
            );
        }
        for family in &self.monospace {
            line(&mut out, b"M", &[family.as_bytes()]);
        }
        for face in &self.faces {
            let index = face.index.to_string();
            let weight = face.weight.to_string();
            let stretch = face.stretch.to_string();
            let path = path_bytes(&face.path);
            let mut fields: Vec<&[u8]> = vec![
                index.as_bytes(),
                std::slice::from_ref(&face.style),
                weight.as_bytes(),
                stretch.as_bytes(),
                if face.monospaced { b"1" } else { b"0" },
                &path,
                face.post_script_name.as_bytes(),
            ];
            fields.extend(face.families.iter().map(|f| f.as_bytes()));
            line(&mut out, b"F", &fields);
        }
        out
    }

    pub fn parse(data: &[u8]) -> Option<IndexFile> {
        let mut lines = data.split(|&b| b == b'\n');
        if lines.next()? != MAGIC {
            return None;
        }
        let mut file = IndexFile::default();
        let mut have_key = false;
        for raw in lines {
            if raw.is_empty() {
                continue;
            }
            let fields: Vec<Vec<u8>> = raw.split(|&b| b == b'\t').map(unescape).collect();
            let (kind, rest) = fields.split_first()?;
            match kind.as_slice() {
                b"K" => {
                    file.key = utf8(rest.first()?)?;
                    have_key = true;
                }
                b"W" => {
                    let [secs, nanos, path] = rest else {
                        return None;
                    };
                    let stamp = if secs == b"-" {
                        None
                    } else {
                        Some((number(secs)?, number(nanos)?))
                    };
                    file.watched.push((bytes_path(path), stamp));
                }
                b"M" => file.monospace.push(utf8(rest.first()?)?),
                b"F" => {
                    if rest.len() < 8 {
                        return None;
                    }
                    let style = match rest[1].as_slice() {
                        [s @ (b'n' | b'i' | b'o')] => *s,
                        _ => return None,
                    };
                    let stretch: u16 = number(&rest[3])?;
                    if !(1..=9).contains(&stretch) {
                        return None;
                    }
                    file.faces.push(FaceRecord {
                        index: number(&rest[0])?,
                        style,
                        weight: number(&rest[2])?,
                        stretch,
                        monospaced: rest[4] == b"1",
                        path: bytes_path(&rest[5]),
                        post_script_name: utf8(&rest[6])?,
                        families: rest[7..].iter().map(|f| utf8(f)).collect::<Option<_>>()?,
                    });
                }
                _ => return None,
            }
        }
        have_key.then_some(file)
    }
}

fn line(out: &mut Vec<u8>, kind: &[u8], fields: &[&[u8]]) {
    out.extend_from_slice(kind);
    for field in fields {
        out.push(b'\t');
        escape(out, field);
    }
    out.push(b'\n');
}

fn escape(out: &mut Vec<u8>, field: &[u8]) {
    for &b in field {
        match b {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\t' => out.extend_from_slice(b"\\t"),
            b'\n' => out.extend_from_slice(b"\\n"),
            _ => out.push(b),
        }
    }
}

fn unescape(field: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(field.len());
    let mut iter = field.iter();
    while let Some(&b) = iter.next() {
        if b == b'\\' {
            match iter.next() {
                Some(b't') => out.push(b'\t'),
                Some(b'n') => out.push(b'\n'),
                Some(&other) => out.push(other),
                None => out.push(b'\\'),
            }
        } else {
            out.push(b);
        }
    }
    out
}

fn utf8(bytes: &[u8]) -> Option<String> {
    String::from_utf8(bytes.to_vec()).ok()
}

fn number<T: std::str::FromStr>(bytes: &[u8]) -> Option<T> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn bytes_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

#[cfg(not(unix))]
fn bytes_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> IndexFile {
        IndexFile {
            key: "/a\u{1f}/b".to_owned(),
            watched: vec![
                (PathBuf::from("/fonts"), Some((1_700_000_000, 123))),
                (PathBuf::from("/missing dir"), None),
            ],
            monospace: vec!["DejaVu Sans Mono".to_owned()],
            faces: vec![
                FaceRecord {
                    path: PathBuf::from("/fonts/A b.ttc"),
                    index: 3,
                    style: b'i',
                    weight: 700,
                    stretch: 5,
                    monospaced: true,
                    post_script_name: "A-BoldItalic".to_owned(),
                    families: vec!["A".to_owned(), "Ä lokalisiert".to_owned()],
                },
                FaceRecord {
                    path: PathBuf::from("/fonts/we\tird\\name\n.otf"),
                    index: 0,
                    style: b'n',
                    weight: 400,
                    stretch: 3,
                    monospaced: false,
                    post_script_name: String::new(),
                    families: vec!["Tab\tFamily".to_owned()],
                },
            ],
        }
    }

    #[test]
    fn round_trips() {
        let file = sample();
        assert_eq!(IndexFile::parse(&file.serialize()), Some(file));
    }

    #[test]
    fn rejects_bad_magic_and_truncation() {
        let data = sample().serialize();
        assert!(IndexFile::parse(b"something else\n").is_none());
        assert!(IndexFile::parse(b"").is_none());
        // Every prefix either parses (cut at a line end) or is rejected,
        // and never panics.
        for len in 0..data.len() {
            let _ = IndexFile::parse(&data[..len]);
        }
    }

    #[test]
    fn rejects_bad_fields() {
        let bad = [
            "meltty-font-index\t2\nK\tk\nF\tx\tn\t400\t5\t0\tp\tps\tfam\n",
            "meltty-font-index\t2\nK\tk\nF\t0\tq\t400\t5\t0\tp\tps\tfam\n",
            "meltty-font-index\t2\nK\tk\nF\t0\tn\t400\t10\t0\tp\tps\tfam\n",
            "meltty-font-index\t2\nK\tk\nF\t0\tn\t400\t5\t0\tp\tps\n",
            "meltty-font-index\t2\nK\tk\nW\t1\tp\n",
            "meltty-font-index\t2\nK\tk\nX\tfoo\n",
            "meltty-font-index\t2\nF\t0\tn\t400\t5\t0\tp\tps\tfam\n",
        ];
        for data in bad {
            assert!(IndexFile::parse(data.as_bytes()).is_none(), "{data:?}");
        }
    }

    #[test]
    fn freshness_tracks_mtimes() {
        let dir = std::env::temp_dir();
        let fresh = IndexFile {
            watched: vec![(dir.clone(), stamp(&dir))],
            ..IndexFile::default()
        };
        assert!(fresh.is_fresh());
        let stale = IndexFile {
            watched: vec![(dir, Some((1, 2)))],
            ..IndexFile::default()
        };
        assert!(!stale.is_fresh());
        let gone = IndexFile {
            watched: vec![(PathBuf::from("/definitely/not/here"), None)],
            ..IndexFile::default()
        };
        assert!(gone.is_fresh());
    }
}
