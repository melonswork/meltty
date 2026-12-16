//! Copy with Colours: the selection as HTML and RTF, in the colours and
//! styles (bold, italic, underline, strikethrough) it has on screen, for
//! pasting into documents, mail and chat. The plain text goes with it.
//!
//! Colours are resolved with the terminal's palette, so the copy looks
//! like the screen in the theme in effect: inverse swaps them, hidden
//! text takes the background colour. A selection longer than
//! [`MAX_CELLS`] is cut there.

use std::fmt::Write as _;

use meltty_term::{CellFlags, Rgb, SelectionRange, TermModes, Terminal, UnderlineStyle};

/// The most cells copied with their colours (the HTML of a cell can be
/// fifty times its text).
pub const MAX_CELLS: usize = 200_000;

/// Text attributes a span keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    /// SGR 1.
    pub bold: bool,
    /// SGR 3.
    pub italic: bool,
    /// Any underline.
    pub underline: bool,
    /// SGR 9.
    pub strike: bool,
}

/// Text in one colour and style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// The text.
    pub text: String,
    /// Its colour.
    pub fg: Rgb,
    /// Its background.
    pub bg: Rgb,
    /// Its attributes.
    pub style: Style,
}

/// Styled lines of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Styled {
    /// The lines, each a run of spans.
    pub lines: Vec<Vec<Span>>,
    /// The default text colour.
    pub fg: Rgb,
    /// The default background.
    pub bg: Rgb,
}

/// The selection of `term` with its colours, or `None` without one.
pub fn selection(term: &Terminal) -> Option<Styled> {
    let range = term.selection_range()?;
    Some(range_styled(term, range))
}

/// The cells of `range` in `term` as styled lines: rows joined into one
/// line where they soft-wrap (not in a block selection), trailing blanks
/// and empty lines dropped, wide characters once.
pub fn range_styled(term: &Terminal, range: SelectionRange) -> Styled {
    let palette = term.palette();
    let reverse = term.modes().contains(TermModes::REVERSE_VIDEO);
    let (default_fg, default_bg) = palette.defaults(reverse);
    let grid = term.grid();
    let mut lines: Vec<Vec<Span>> = vec![Vec::new()];
    let mut budget = MAX_CELLS;
    let (left, right) = (
        range.start.col.min(range.end.col),
        range.start.col.max(range.end.col),
    );
    for line in range.start.line..=range.end.line {
        let Some(row) = grid.line(line) else { continue };
        let cells = row.cells();
        let (from, to) = if range.block {
            (left, right)
        } else {
            let from = if line == range.start.line {
                range.start.col
            } else {
                0
            };
            let to = if line == range.end.line {
                range.end.col
            } else {
                cells.len().saturating_sub(1)
            };
            (from, to)
        };
        let spans = lines.last_mut().expect("lines starts with one");
        for cell in cells.iter().take(to + 1).skip(from) {
            if cell
                .flags
                .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
            {
                continue;
            }
            if budget == 0 {
                break;
            }
            budget -= 1;
            let (mut fg, mut bg) = (
                palette.resolve(cell.fg, default_fg),
                palette.resolve(cell.bg, default_bg),
            );
            if cell.flags.contains(CellFlags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(CellFlags::HIDDEN) {
                fg = bg;
            }
            let style = Style {
                bold: cell.flags.contains(CellFlags::BOLD),
                italic: cell.flags.contains(CellFlags::ITALIC),
                underline: cell.underline != UnderlineStyle::None,
                strike: cell.flags.contains(CellFlags::STRIKETHROUGH),
            };
            match spans.last_mut() {
                Some(span) if span.fg == fg && span.bg == bg && span.style == style => {
                    cell.push_text(&mut span.text);
                }
                _ => {
                    let mut text = String::new();
                    cell.push_text(&mut text);
                    spans.push(Span {
                        text,
                        fg,
                        bg,
                        style,
                    });
                }
            }
        }
        trim_end(spans);
        let joined = !range.block && row.is_wrapped() && line != range.end.line;
        if !joined && line != range.end.line {
            lines.push(Vec::new());
        }
        if budget == 0 {
            break;
        }
    }
    while lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    Styled {
        lines,
        fg: default_fg,
        bg: default_bg,
    }
}

/// Drop blanks at the end of a line.
fn trim_end(spans: &mut Vec<Span>) {
    while let Some(span) = spans.last_mut() {
        let kept = span.text.trim_end_matches([' ', '\0']).len();
        span.text.truncate(kept);
        if !span.text.is_empty() {
            break;
        }
        spans.pop();
    }
}

impl Styled {
    /// The text without styles, lines ending in `\n` but the last.
    pub fn plain(&self) -> String {
        let mut out = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            for span in line {
                out.push_str(&span.text);
            }
        }
        out
    }

    /// An HTML fragment: a `<pre>` in the default colours and `font`
    /// (`size` points), a `<span>` per change of colour or style.
    pub fn html(&self, font: &str, size: f32) -> String {
        let mut out = String::new();
        let _ = write!(
            out,
            "<meta charset=\"utf-8\"><pre style=\"background-color:{};color:{};\
             font-family:{},monospace;font-size:{}pt;padding:6px\">",
            hex(self.bg),
            hex(self.fg),
            html_escape(&css_font(font)),
            size
        );
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            for span in line {
                let mut style = String::new();
                if span.fg != self.fg {
                    let _ = write!(style, "color:{};", hex(span.fg));
                }
                if span.bg != self.bg {
                    let _ = write!(style, "background-color:{};", hex(span.bg));
                }
                if span.style.bold {
                    style.push_str("font-weight:bold;");
                }
                if span.style.italic {
                    style.push_str("font-style:italic;");
                }
                match (span.style.underline, span.style.strike) {
                    (true, true) => style.push_str("text-decoration:underline line-through;"),
                    (true, false) => style.push_str("text-decoration:underline;"),
                    (false, true) => style.push_str("text-decoration:line-through;"),
                    (false, false) => {}
                }
                let text = html_escape(&span.text);
                if style.is_empty() {
                    out.push_str(&text);
                } else {
                    let _ = write!(out, "<span style=\"{style}\">{text}</span>");
                }
            }
        }
        out.push_str("</pre>");
        out
    }

    /// An RTF document in `font` (`size` points) with the colours and
    /// styles.
    pub fn rtf(&self, font: &str, size: f32) -> String {
        let mut colors = vec![self.fg, self.bg];
        let index = |c: Rgb, colors: &mut Vec<Rgb>| match colors.iter().position(|&k| k == c) {
            Some(i) => i + 1,
            None => {
                colors.push(c);
                colors.len()
            }
        };
        let mut body = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                body.push_str("\\line\n");
            }
            for span in line {
                let (fg, bg) = (index(span.fg, &mut colors), index(span.bg, &mut colors));
                let s = span.style;
                let _ = write!(
                    body,
                    "{{\\cf{fg}\\cb{bg}\\highlight{bg}{}{}{}{} ",
                    if s.bold { "\\b" } else { "" },
                    if s.italic { "\\i" } else { "" },
                    if s.underline { "\\ul" } else { "" },
                    if s.strike { "\\strike" } else { "" },
                );
                rtf_escape(&span.text, &mut body);
                body.push('}');
            }
        }
        let mut out = String::from("{\\rtf1\\ansi\\ansicpg1252\\deff0{\\fonttbl{\\f0\\fmodern ");
        rtf_escape(font, &mut out);
        out.push_str(";}}\n{\\colortbl;");
        for c in &colors {
            let _ = write!(out, "\\red{}\\green{}\\blue{};", c.r, c.g, c.b);
        }
        let _ = write!(
            out,
            "}}\n\\f0\\fs{}\\cf1\\cb2\\highlight2\n{body}}}",
            (size * 2.0).round() as u32
        );
        out
    }
}

/// `#rrggbb`.
fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// A font family for CSS: quoted, quotes and backslashes dropped.
fn css_font(font: &str) -> String {
    let name: String = font.chars().filter(|c| !"'\"\\;<>".contains(*c)).collect();
    format!("'{name}'")
}

/// Text for HTML: `&`, `<`, `>` and `"` escaped.
fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// Text for RTF: `\`, `{` and `}` escaped, everything beyond ASCII as
/// `\uN?` (UTF-16, signed).
fn rtf_escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '\\' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            c if c.is_ascii_control() => {}
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{}?", *unit as i16);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use meltty_term::{Point, TermConfig, TermSize};

    use super::*;

    fn term(input: &[u8]) -> Terminal {
        let mut t = Terminal::new(TermSize::new(20, 4), TermConfig::default());
        t.advance(input);
        t
    }

    fn all(t: &Terminal) -> Styled {
        let end = Point::new(t.grid().screen_top_line() + 3, 19);
        let start = Point::new(t.grid().screen_top_line(), 0);
        range_styled(t, SelectionRange::new(start, end, false))
    }

    #[test]
    fn spans_follow_colours_and_styles() {
        let t = term(b"plain \x1b[1;31mred\x1b[0m \x1b[7minv\x1b[0m\r\n\x1b[3;4mx\x1b[0m");
        let s = all(&t);
        assert_eq!(s.plain(), "plain red inv\nx");
        let first = &s.lines[0];
        assert_eq!(first[0].text, "plain ");
        assert_eq!(first[1].text, "red");
        assert!(first[1].style.bold);
        assert_ne!(first[1].fg, s.fg);
        assert_eq!(first[3].text, "inv");
        assert_eq!((first[3].fg, first[3].bg), (s.bg, s.fg), "inverse");
        let x = &s.lines[1][0];
        assert!(x.style.italic && x.style.underline);
        // Two lines, the blank rows after them dropped.
        assert_eq!(s.lines.len(), 2);
    }

    #[test]
    fn wrapped_rows_are_one_line_and_wide_characters_count_once() {
        let t = term("0123456789012345678x日本".as_bytes());
        let s = all(&t);
        assert_eq!(
            s.lines[0]
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>(),
            "0123456789012345678x日本"
        );
    }

    #[test]
    fn html_escapes_and_styles() {
        let t = term(b"<a href=\"x\">&\x1b[1;32mok\x1b[0m");
        let html = all(&t).html("Font\"<x>", 12.0);
        assert!(html.starts_with("<meta charset=\"utf-8\"><pre style=\""));
        assert!(html.contains("&lt;a href=&quot;x&quot;&gt;&amp;"), "{html}");
        assert!(html.contains("font-weight:bold;\">ok</span>"), "{html}");
        assert!(html.contains("font-family:'Fontx',monospace"), "{html}");
        assert!(html.ends_with("</pre>"));
    }

    #[test]
    fn rtf_escapes_and_lists_colours() {
        let t = term("{a}\\ \x1b[31mżółw 🐢\x1b[0m".as_bytes());
        let rtf = all(&t).rtf("Menlo", 13.0);
        assert!(rtf.starts_with("{\\rtf1\\ansi"), "{rtf}");
        assert!(rtf.contains("\\{a\\}\\\\ "), "{rtf}");
        // ż is U+017C; the turtle a surrogate pair.
        assert!(rtf.contains("\\u380?"), "{rtf}");
        assert!(rtf.contains("\\u-10179?\\u-9182?"), "{rtf}");
        assert!(rtf.contains("\\fs26"));
        assert_eq!(rtf.matches("\\red").count(), 3, "fg, bg and red: {rtf}");
        assert!(rtf.ends_with('}'));
    }

    #[test]
    fn huge_selections_are_cut() {
        let mut t = Terminal::new(TermSize::new(200, 50), TermConfig::default());
        for _ in 0..3000 {
            t.advance(&[b'x'; 200]);
            t.advance(b"\r\n");
        }
        let start = Point::new(t.grid().first_line(), 0);
        let end = Point::new(t.grid().end_line() - 1, 199);
        let s = range_styled(&t, SelectionRange::new(start, end, false));
        assert!(s.plain().len() <= MAX_CELLS + 3000);
    }
}
