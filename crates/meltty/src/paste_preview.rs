//! What the paste confirmation shows of the text about to be pasted
//! (`terminal.confirm_paste`): its first lines, control characters made
//! visible, and how much more there is.
//!
//! Lines are counted as the question counts them ([`count_lines`]): the
//! ones with something in them, broken by LF, CR LF or CR. Blank lines
//! between them show as one empty row, however many there are.
//!
//! Only the start of the text is looked at for the lines shown (at most
//! [`MAX_LINES`] rows of at most [`MAX_LINE_CHARS`] characters), so a
//! preview of a huge paste costs a scan for its line breaks and nothing
//! more; the painter cuts each line to the pane's width.

use std::fmt::Write as _;

/// Most rows shown (lines, and the empty rows between them).
pub const MAX_LINES: usize = 5;

/// Most characters kept of a line (the painter cuts them to the pane's
/// width, which is less).
pub const MAX_LINE_CHARS: usize = 512;

/// The start of a paste as the confirmation shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PastePreview {
    /// The first lines, at most [`MAX_LINES`] rows: blank lines before
    /// the first are left out, and a run of them between two is one
    /// empty row (never the last).
    pub lines: Vec<PreviewLine>,
    /// Lines in the whole text, as [`count_lines`] counts them.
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
    /// [`MAX_LINE_CHARS`] characters. Empty for the row that stands for
    /// blank lines.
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
        // Blank lines since the last line shown.
        let mut gap = false;
        while lines.len() < MAX_LINES && !rest.is_empty() {
            let (line, next) = split_line(rest);
            rest = next;
            if is_blank(line) {
                gap = !lines.is_empty();
                continue;
            }
            if gap {
                // The empty row only with the line after it.
                if lines.len() + 2 > MAX_LINES {
                    break;
                }
                lines.push(PreviewLine::default());
                gap = false;
            }
            lines.push(visible(line));
        }
        PastePreview {
            lines,
            total_lines: count_lines(text),
            bytes: text.len(),
        }
    }

    /// How many lines are not among the first `shown` rows.
    pub fn more_lines(&self, shown: usize) -> usize {
        let lines = self.lines.iter().take(shown);
        let shown = lines.filter(|l| !l.text.is_empty()).count();
        self.total_lines.saturating_sub(shown)
    }

    /// The line under the first `shown` rows: how many more lines there
    /// are and how big the text is ("+12 more lines · 3.4 KB"); `None`
    /// when `shown` have them all.
    pub fn more(&self, shown: usize) -> Option<String> {
        let more = self.more_lines(shown);
        if more == 0 {
            return None;
        }
        let noun = if more == 1 { "line" } else { "lines" };
        Some(format!(
            "+{} more {noun} · {}",
            grouped(more),
            size(self.bytes)
        ))
    }
}

/// Lines in `text` with something in them (not only spaces and tabs),
/// broken by LF, CR LF or CR: what a paste into a shell runs, one by one.
/// The paste question counts them so too.
pub fn count_lines(text: &str) -> usize {
    let mut lines = 0;
    let mut filled = false;
    for &b in text.as_bytes() {
        match b {
            b'\n' | b'\r' => {
                lines += usize::from(filled);
                filled = false;
            }
            b' ' | b'\t' | 0x0b | 0x0c => {}
            _ => filled = true,
        }
    }
    lines + usize::from(filled)
}

/// Whether `line` has nothing in it, as [`count_lines`] sees it.
fn is_blank(line: &str) -> bool {
    line.bytes()
        .all(|b| matches!(b, b' ' | b'\t' | 0x0b | 0x0c))
}

/// `n` with its thousands set apart: "99,995".
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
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
        assert_eq!(p.more(4).as_deref(), Some("+36 more lines · 311 bytes"));
        let p = PastePreview::new("1\n2\n3\n4\n5\n6");
        assert_eq!(p.more(5).as_deref(), Some("+1 more line · 11 bytes"));
        // A big one: only its start is copied.
        let big = "x".repeat(10_000) + "\n" + &"y\n".repeat(2_000_000);
        let p = PastePreview::new(&big);
        assert_eq!(p.total_lines, 2_000_001);
        assert_eq!(p.lines[0].text.chars().count(), MAX_LINE_CHARS + 1);
        assert!(p.lines[0].text.ends_with('…'));
        assert_eq!(p.more(5).as_deref(), Some("+1,999,996 more lines · 3.8 MB"));
    }

    #[test]
    fn blank_lines_are_one_empty_row_and_not_counted() {
        let p = PastePreview::new("make\n\nmake install\n\n\nmake test\n");
        assert_eq!(texts(&p), ["make", "", "make install", "", "make test"]);
        assert_eq!(p.total_lines, 3);
        assert_eq!(p.more(5), None);
        // Blank lines before the first and after the last are left out.
        let p = PastePreview::new("\n \n\tls\r\n\r\n");
        assert_eq!(texts(&p), ["→ls"]);
        assert_eq!(p.total_lines, 1);
        // An empty row never ends the preview.
        let p = PastePreview::new("a\nb\nc\nd\n\ne\nf\n");
        assert_eq!(texts(&p), ["a", "b", "c", "d"]);
        assert_eq!(p.more(4).as_deref(), Some("+2 more lines · 13 bytes"));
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
        assert_eq!(count_lines("a\r\rb"), 2, "blank lines are not counted");
        assert_eq!(count_lines("\n \t\n"), 0);
        assert_eq!(count_lines("make\n\nmake install\n\n\nmake test\n"), 3);
    }

    #[test]
    fn big_numbers_are_grouped() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(99_995), "99,995");
        assert_eq!(grouped(1_999_996), "1,999,996");
    }
}
