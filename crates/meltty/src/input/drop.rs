//! Files dropped on a window: their paths, quoted for a shell, are
//! pasted into the focused pane.
//!
//! Paths with only safe characters are pasted as they are; others go in
//! single quotes; paths with control characters (or bytes that are not
//! UTF-8) use `$'…'` with escapes, so a file name can never smuggle a
//! line break or an escape sequence into the paste.

use std::path::Path;

/// Characters that need no quoting anywhere in a word.
fn is_safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c)
}

/// `path` as one shell word, followed by a space (so several dropped
/// files paste as separate arguments).
pub fn shell_quoted(path: &Path) -> String {
    let mut out = quote(path.as_os_str().as_encoded_bytes());
    out.push(' ');
    out
}

/// `bytes` (a path) quoted for POSIX shells, bash and zsh.
fn quote(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok("") => "''".to_owned(),
        // No leading `-`, `~` or `=` (zsh expands `=cmd`): those quote.
        Ok(s) if s.chars().all(is_safe) && !s.starts_with(['-', '~', '=']) => s.to_owned(),
        Ok(s) if !s.chars().any(char::is_control) => {
            format!("'{}'", s.replace('\'', r"'\''"))
        }
        _ => ansi_c_quote(bytes),
    }
}

/// `$'…'` quoting: printable UTF-8 as is, everything else escaped.
fn ansi_c_quote(bytes: &[u8]) -> String {
    let mut out = String::from("$'");
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.push_str(r"\\"),
                '\'' => out.push_str(r"\'"),
                '\n' => out.push_str(r"\n"),
                '\t' => out.push_str(r"\t"),
                '\r' => out.push_str(r"\r"),
                c if c.is_control() => {
                    // Control characters are below U+00A0: one or two
                    // UTF-8 bytes, each written as `\xHH`.
                    let mut buf = [0; 4];
                    for b in c.encode_utf8(&mut buf).bytes() {
                        out.push_str(&format!(r"\x{b:02x}"));
                    }
                }
                c => out.push(c),
            }
        }
        for b in chunk.invalid() {
            out.push_str(&format!(r"\x{b:02x}"));
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> String {
        shell_quoted(Path::new(s))
    }

    #[test]
    fn plain_paths_stay_plain() {
        assert_eq!(q("/Users/me/notes.txt"), "/Users/me/notes.txt ");
        assert_eq!(q("/tmp/a-b_c+d,e:f@g%h"), "/tmp/a-b_c+d,e:f@g%h ");
    }

    #[test]
    fn spaces_and_shell_characters_are_single_quoted() {
        assert_eq!(q("/tmp/My Documents"), "'/tmp/My Documents' ");
        assert_eq!(q("/tmp/$(rm -rf ~)"), "'/tmp/$(rm -rf ~)' ");
        assert_eq!(q("/tmp/a*b?[c]"), "'/tmp/a*b?[c]' ");
        assert_eq!(q("/tmp/日本"), "'/tmp/日本' ");
        assert_eq!(q("~/x"), "'~/x' ");
        assert_eq!(q("=ls"), "'=ls' ");
        assert_eq!(q("-rf"), "'-rf' ");
    }

    #[test]
    fn single_quotes_are_closed_escaped_and_reopened() {
        assert_eq!(q("/tmp/it's"), r"'/tmp/it'\''s' ");
    }

    #[test]
    fn control_characters_use_ansi_c_quoting() {
        assert_eq!(q("/tmp/a\nb"), r"$'/tmp/a\nb' ");
        assert_eq!(q("/tmp/\x1b[31m'x\\"), r"$'/tmp/\x1b[31m\'x\\' ");
        assert_eq!(q("/tmp/\u{85}"), r"$'/tmp/\xc2\x85' ");
        let quoted = q("/tmp/evil\n\x07\x1b]0;x\x07");
        assert!(!quoted.chars().any(char::is_control), "{quoted:?}");
    }

    #[cfg(unix)]
    #[test]
    fn bytes_that_are_not_utf8_are_escaped() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(OsStr::from_bytes(b"/tmp/\xffname"));
        assert_eq!(shell_quoted(path), r"$'/tmp/\xffname' ");
    }

    #[test]
    fn empty_paths_are_an_empty_word() {
        assert_eq!(q(""), "'' ");
    }
}
