//! The shell's working directory (OSC 7).
//!
//! Shells report it as a URL: `OSC 7 ; file://host/path ST` with the path
//! percent-encoded, or kitty's `kitty-shell-cwd://host/path` with the path
//! as is. The host may be empty (`file:///tmp`).

use std::path::PathBuf;

use crate::event::{TermEvent, WorkingDirectory};
use crate::term::Terminal;

/// Longest path accepted, in bytes (Linux's `PATH_MAX`).
const MAX_PATH_BYTES: usize = 4096;
/// Longest host name accepted, in bytes.
const MAX_HOST_BYTES: usize = 255;

impl Terminal {
    /// OSC 7: `file://host/path`.
    pub(super) fn osc_cwd(&mut self, url: &[u8]) {
        match parse_cwd_url(url) {
            Some(cwd) => self.set_working_directory(cwd),
            None => log::debug!(
                "ignoring OSC 7 {:?}",
                String::from_utf8_lossy(&url[..url.len().min(64)])
            ),
        }
    }

    /// Record the working directory, telling the owner if it changed.
    pub(crate) fn set_working_directory(&mut self, cwd: WorkingDirectory) {
        if self.cwd.as_ref() != Some(&cwd) {
            self.cwd = Some(cwd.clone());
            self.push_event(TermEvent::CwdChanged(cwd));
        }
    }
}

/// Parse an OSC 7 URL. `None` for other schemes, relative or overlong
/// paths and paths that are not UTF-8.
pub(crate) fn parse_cwd_url(url: &[u8]) -> Option<WorkingDirectory> {
    let (rest, encoded) = if let Some(rest) = strip_prefix_ignore_case(url, b"file://") {
        (rest, true)
    } else {
        (strip_prefix_ignore_case(url, b"kitty-shell-cwd://")?, false)
    };
    let slash = rest.iter().position(|&b| b == b'/')?;
    let (host, path) = rest.split_at(slash);
    let path = if encoded {
        percent_decode(path)
    } else {
        path.to_vec()
    };
    if path.len() > MAX_PATH_BYTES || host.len() > MAX_HOST_BYTES || path.contains(&0) {
        return None;
    }
    let path = String::from_utf8(path).ok()?;
    let host = std::str::from_utf8(host).ok()?;
    if host.chars().any(char::is_control) {
        return None;
    }
    Some(WorkingDirectory {
        host: (!host.is_empty()).then(|| host.to_owned()),
        path: PathBuf::from(path),
    })
}

fn strip_prefix_ignore_case<'a>(bytes: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    (bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| &bytes[prefix.len()..])
}

/// Decode `%XX` escapes; malformed escapes are kept as they are.
pub(crate) fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(&[hi, lo]) = bytes.get(i + 1..i + 3)
            && let (Some(hi), Some(lo)) = (hex_value(hi), hex_value(lo))
        {
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn hex_value(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode(b"/a%20b"), b"/a b");
        assert_eq!(percent_decode(b"%2f%2F"), b"//");
        assert_eq!(percent_decode(b"%zz%4"), b"%zz%4");
        assert_eq!(percent_decode(b"%C5%BC"), "ż".as_bytes());
        assert_eq!(percent_decode(b"100%"), b"100%");
    }

    #[test]
    fn urls() {
        let cwd = |s: &[u8]| parse_cwd_url(s).map(|c| (c.host, c.path));
        assert_eq!(
            cwd(b"file://box/home/me"),
            Some((Some("box".into()), "/home/me".into()))
        );
        assert_eq!(cwd(b"file:///tmp"), Some((None, "/tmp".into())));
        assert_eq!(cwd(b"FILE:///tmp"), Some((None, "/tmp".into())));
        assert_eq!(
            cwd(b"kitty-shell-cwd://box/a%20b"),
            Some((Some("box".into()), "/a%20b".into())),
            "kitty's form is not encoded"
        );
        assert_eq!(cwd(b"file://box"), None, "no path");
        assert_eq!(cwd(b"http://box/x"), None);
        assert_eq!(cwd(b"/tmp"), None);
        assert_eq!(cwd(b"file:///a%FFb"), None, "not UTF-8");
        assert_eq!(cwd(b"file:///a%00b"), None, "NUL");
        assert_eq!(cwd(b"file://b\x01x/tmp"), None, "control in host");
    }
}
