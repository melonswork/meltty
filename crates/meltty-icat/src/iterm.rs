//! iTerm2's inline images (OSC 1337 `File=`), for terminals that answer
//! but do not speak the kitty graphics protocol (iTerm2 itself, mintty).
//!
//! <https://iterm2.com/documentation-images.html>

use std::io::{self, Write};

use crate::base64;
use crate::kitty::Out;

/// Show the image file `data` inline at the cursor, fitted into `cols` ×
/// `rows` cells (stretched to them unless `preserve_aspect`). The
/// terminal decodes it (animated GIFs play) and moves the cursor past it.
pub fn show<W: Write>(
    out: &mut Out<W>,
    name: &str,
    data: &[u8],
    cols: u32,
    rows: u32,
    preserve_aspect: bool,
) -> io::Result<()> {
    let mut seq = Vec::with_capacity(base64::encoded_len(data.len()) + 128);
    seq.extend_from_slice(b"\x1b]1337;File=inline=1;size=");
    seq.extend_from_slice(data.len().to_string().as_bytes());
    seq.extend_from_slice(b";name=");
    base64::encode_into(name.as_bytes(), &mut seq);
    seq.extend_from_slice(format!(";width={cols};height={rows}").as_bytes());
    if !preserve_aspect {
        seq.extend_from_slice(b";preserveAspectRatio=0");
    }
    seq.push(b':');
    base64::encode_into(data, &mut seq);
    seq.push(0x07);
    out.seq(&seq)
}

/// Whether the terminal that gave this XTVERSION answer, or the
/// environment, says it shows iTerm2's inline images.
pub fn supported(version: Option<&str>, env: impl Fn(&str) -> Option<String>) -> bool {
    let known = |name: &str| {
        let name = name.to_ascii_lowercase();
        ["iterm2", "iterm.app", "wezterm", "mintty"]
            .iter()
            .any(|t| name.starts_with(t))
    };
    version.is_some_and(known)
        || env("LC_TERMINAL").is_some_and(|v| known(&v))
        || env("TERM_PROGRAM").is_some_and(|v| known(&v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kitty::Wrap;

    #[test]
    fn file_sequence() {
        let mut out = Out::new(Vec::new(), Wrap::None);
        show(&mut out, "a.png", b"PNGDATA", 10, 4, true).unwrap();
        let s = String::from_utf8(out.into_inner()).unwrap();
        assert_eq!(
            s,
            "\x1b]1337;File=inline=1;size=7;name=YS5wbmc=;width=10;height=4:UE5HREFUQQ==\x07"
        );
        let mut out = Out::new(Vec::new(), Wrap::None);
        show(&mut out, "a", b"x", 1, 1, false).unwrap();
        let s = String::from_utf8(out.into_inner()).unwrap();
        assert!(s.contains(";preserveAspectRatio=0:"));
    }

    #[test]
    fn terminals_that_show_them() {
        let none = |_: &str| None;
        assert!(supported(Some("iTerm2 3.5.4"), none));
        assert!(supported(Some("WezTerm 20240203"), none));
        assert!(!supported(Some("xterm(390)"), none));
        assert!(!supported(None, none));
        let iterm = |name: &str| (name == "LC_TERMINAL").then(|| "iTerm2".to_owned());
        assert!(supported(None, iterm));
    }
}
