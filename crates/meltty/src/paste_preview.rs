//! What the paste confirmation shows of the text about to be pasted
//! (`terminal.confirm_paste`): its first lines, control characters made
//! visible, and how much more there is.
//!
//! Only the start of the text is looked at for the lines shown (at most
//! [`MAX_LINES`] lines of at most [`MAX_LINE_CHARS`] characters), so a
//! preview of a huge paste costs a scan for its line breaks and nothing
//! more; the painter cuts each line to the pane's width.

use std::fmt::Write as _;

/// Most lines shown.
pub const MAX_LINES: usize = 5;

/// Most characters kept of a line (the painter cuts them to the pane's
/// width, which is less).
pub const MAX_LINE_CHARS: usize = 512;

/// The start of a paste as the confirmation shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PastePreview {
    /// The first lines, at most [`MAX_LINES`].
    pub lines: Vec<PreviewLine>,
    /// Lines in the whole text (a line break at the very end ends the
    /// last line; it starts none).
    pub total_lines: usize,
    /// Size of the text in bytes.
    pub bytes: usize,
}

/// A line of a [`PastePreview`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewLine {
    /// The line with its control characters made visible: Esc as `␛`, a
    /// tab as `→`, others as `^C` (`^?` for Delete), C1 controls as Esc
    /// and their 7-bit letter (`␛[` for CSI); cut with `…` after
    /// [`MAX_LINE_CHARS`] characters.
    pub text: String,
    /// Byte ranges of `text` that stand for control characters, in
    /// order, for the painter to set apart.
    pub controls: Vec<(usize, usize)>,
}

impl PastePreview {
    /// The preview of `text`.
    pub fn new(text: &str) -> PastePreview {
        let mut lines = Vec::new();
        let mut rest = text;
        while lines.len() < MAX_LINES && !rest.is_empty() {
            let (line, next) = split_line(rest);
            lines.push(visible(line));
            rest = next;
        }
        let total_lines = lines.len() + count_lines(rest);
        PastePreview {
            lines,
            total_lines,
            bytes: text.len(),
        }
    }

    /// The line under the first `shown` lines: how many more lines there
    /// are and how big the text is ("+12 more lines · 3.4 KB"); `None`
    /// when `shown` are all.
    pub fn more(&self, shown: usize) -> Option<String> {
        let more = self.total_lines.checked_sub(shown).filter(|&n| n > 0)?;
        let noun = if more == 1 { "line" } else { "lines" };
        Some(format!("+{more} more {noun} · {}", size(self.bytes)))
    }
}

/// The first line of `text` and what follows its line break (LF, CR LF
/// or CR).
fn split_line(text: &str) -> (&str, &str) {
    match text.find(['\n', '\r']) {
        Some(i) => {
            let after = if text[i..].starts_with("\r\n") {
                i + 2
            } else {
                i + 1
            };
            (&text[..i], &text[after..])
        }
        None => (text, ""),
    }
}

/// Lines in `text`, as [`PastePreview::total_lines`] counts them.
fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let bytes = text.as_bytes();
    let mut breaks = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => breaks += 1,
            b'\r' => {
                breaks += 1;
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let ends_in_break = matches!(bytes.last(), Some(b'\n' | b'\r'));
    breaks + usize::from(!ends_in_break)
}

/// `line` with its control characters made visible, cut at
/// [`MAX_LINE_CHARS`] characters (with `…`).
fn visible(line: &str) -> PreviewLine {
    let mut out = PreviewLine::default();
    for (count, c) in line.chars().enumerate() {
        if count == MAX_LINE_CHARS {
            out.text.push('…');
            break;
        }
        let start = out.text.len();
        match c {
            '\x1b' => out.text.push('␛'),
            '\t' => out.text.push('→'),
            '\x7f' => out.text.push_str("^?"),
            // Below 0x20: the letter 0x40 above it.
            '\0'..='\x1f' => {
                out.text.push('^');
                out.text.push(char::from(c as u8 + 0x40));
            }
            // C1 controls: Esc and the letter 0x40 below them.
            '\u{80}'..='\u{9f}' => {
                out.text.push('␛');
                out.text.push(char::from((u32::from(c) - 0x40) as u8));
            }
            c => {
                out.text.push(c);
                continue;
            }
        }
        out.controls.push((start, out.text.len()));
    }
    out
}

/// `bytes` for people: "512 bytes", "3.4 KB", "12 MB".
fn size(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    let mut out = String::new();
    if bytes < 1024 {
        let noun = if bytes == 1 { "byte" } else { "bytes" };
        let _ = write!(out, "{bytes} {noun}");
    } else if b < KB * KB {
        let _ = write!(out, "{} KB", one_decimal(b / KB));
    } else {
        let _ = write!(out, "{} MB", one_decimal(b / (KB * KB)));
    }
    out
}

/// `x` with one decimal below 10, none from there ("3.4", "12").
fn one_decimal(x: f64) -> String {
    if x < 9.95 {
        format!("{x:.1}")
    } else {
        format!("{x:.0}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(p: &PastePreview) -> Vec<&str> {
        p.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn short_texts_are_shown_whole() {
        let p = PastePreview::new("ls -la\n");
        assert_eq!(texts(&p), ["ls -la"]);
        assert_eq!((p.total_lines, p.bytes), (1, 7));
        assert_eq!(p.more(1), None);
        let p = PastePreview::new("make\r\nmake install\rdone");
        assert_eq!(texts(&p), ["make", "make install", "done"]);
        assert_eq!(p.total_lines, 3);
        let p = PastePreview::new("a\n\nb\n");
        assert_eq!(texts(&p), ["a", "", "b"], "empty lines stay");
        assert!(p.lines.iter().all(|l| l.controls.is_empty()));
    }

    #[test]
    fn control_characters_are_made_visible() {
        let p = PastePreview::new("\x1b[31mred\x1b[0m\tx\x03\x7f\u{9b}2J\0");
        let line = &p.lines[0];
        assert_eq!(line.text, "␛[31mred␛[0m→x^C^?␛[2J^@");
        let marked: Vec<&str> = line
            .controls
            .iter()
            .map(|&(a, b)| &line.text[a..b])
            .collect();
        assert_eq!(marked, ["␛", "␛", "→", "^C", "^?", "␛[", "^@"]);
        // What only looks like one is text.
        let p = PastePreview::new("a → b ^C");
        assert!(p.lines[0].controls.is_empty());
    }

    #[test]
    fn many_lines_show_the_first_five_and_how_many_more() {
        let text: String = (1..=40).map(|i| format!("echo {i}\n")).collect();
        let p = PastePreview::new(&text);
        assert_eq!(p.lines.len(), MAX_LINES);
        assert_eq!(p.lines[4].text, "echo 5");
        assert_eq!(p.total_lines, 40);
        assert_eq!(p.more(5).as_deref(), Some("+35 more lines · 311 bytes"));
        assert_eq!(p.more(39).as_deref(), Some("+1 more line · 311 bytes"));
        assert_eq!(p.more(40), None);
        // A big one: only its start is copied.
        let big = "x".repeat(10_000) + "\n" + &"y\n".repeat(2_000_000);
        let p = PastePreview::new(&big);
        assert_eq!(p.total_lines, 2_000_001);
        assert_eq!(p.lines[0].text.chars().count(), MAX_LINE_CHARS + 1);
        assert!(p.lines[0].text.ends_with('…'));
        assert_eq!(p.more(5).as_deref(), Some("+1999996 more lines · 3.8 MB"));
    }

    #[test]
    fn sizes_read_easily() {
        assert_eq!(size(1), "1 byte");
        assert_eq!(size(1023), "1023 bytes");
        assert_eq!(size(3500), "3.4 KB");
        assert_eq!(size(12 * 1024 + 300), "12 KB");
        assert_eq!(size(5 << 20), "5.0 MB");
    }

    #[test]
    fn line_breaks_of_every_kind_count_once() {
        assert_eq!(count_lines(""), 0);
        assert_eq!(count_lines("a"), 1);
        assert_eq!(count_lines("a\r\nb\r\n"), 2);
        assert_eq!(count_lines("a\r\rb"), 3);
        assert_eq!(count_lines("\n"), 1);
    }
}
