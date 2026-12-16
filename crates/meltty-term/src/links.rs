//! Links under the mouse: OSC 8 hyperlinks and URLs found in the text.
//!
//! [`Terminal::link_at`] is what a click or hover should use: an OSC 8
//! hyperlink on the cell wins, otherwise a URL in the text around it.
//! URLs start with `http://`, `https://`, `ftp://`, `file:` or `mailto:`,
//! may continue across soft wraps, end at whitespace, control characters
//! and `<>"{}|\^` and backticks, and lose trailing punctuation (`.,;:!?'`)
//! and closing brackets that have no opening partner in the URL, so
//! `(see https://example.com/a_(b).)` yields `https://example.com/a_(b)`.
//! [`find_urls`] finds every URL of a text by the same rules.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::cell::{CellFlags, HyperlinkId};
use crate::hyperlink::Hyperlink;
use crate::point::Point;
use crate::search::{LineText, chunk_end, chunk_start};
use crate::selection;
use crate::term::Terminal;

/// The URL pattern (before trimming).
static URL: LazyLock<Regex> = LazyLock::new(|| {
    // A constant pattern: it compiles, which the tests check.
    Regex::new(r#"(?:https?://|ftp://|file:|mailto:)[^\x00-\x1F\x7F-\x9F\s<>"`{}|\\^⟨⟩]+"#)
        .expect("the URL pattern is valid")
});

/// Rows searched around a point for a URL, in each direction.
const MAX_URL_ROWS: u64 = 32;

/// A URL found in the text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UrlMatch {
    /// The URL.
    pub url: String,
    /// Its first cell.
    pub start: Point,
    /// Its last cell.
    pub end: Point,
}

/// A link at a point (see [`Terminal::link_at`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Link {
    /// An OSC 8 hyperlink.
    Hyperlink {
        /// The cell's link id: every cell with this id belongs to the
        /// link (highlight them together).
        id: HyperlinkId,
        /// The link.
        link: Hyperlink,
    },
    /// A URL in the text.
    Url(UrlMatch),
}

impl Link {
    /// The URI to open.
    pub fn uri(&self) -> &str {
        match self {
            Link::Hyperlink { link, .. } => &link.uri,
            Link::Url(url) => &url.url,
        }
    }
}

impl Terminal {
    /// The OSC 8 hyperlink of the cell at `p` (or of the wide character
    /// it is the spacer of), on the active screen.
    pub fn hyperlink_at(&self, p: Point) -> Option<(HyperlinkId, &Hyperlink)> {
        let grid = self.grid();
        let mut cell = selection::cell(grid, p)?;
        if cell.flags.contains(CellFlags::WIDE_SPACER) && p.col > 0 {
            cell = selection::cell(grid, Point::new(p.line, p.col - 1))?;
        }
        let id = cell.hyperlink()?;
        Some((id, self.hyperlink(id)?))
    }

    /// The URL in the text at `p`, if any (see the [module docs](self)).
    pub fn url_at(&self, p: Point) -> Option<UrlMatch> {
        let grid = self.grid();
        let cell = selection::cell(grid, p)?;
        if cell.c == ' ' && !cell.flags.contains(CellFlags::WIDE_SPACER) {
            return None;
        }
        // The logical line around `p`, within limits.
        let mut first = chunk_start(grid, p.line);
        first = first.max(p.line.saturating_sub(MAX_URL_ROWS));
        let last = chunk_end(grid, first).min(p.line + MAX_URL_ROWS);
        let mut text = LineText::default();
        text.fill(grid, first, last);
        let offset = text.offset_of(p)?;
        for range in find_urls(&text.text) {
            if range.start > offset {
                break;
            }
            if offset < range.end {
                let cells = text.match_points(grid, range.clone())?;
                return Some(UrlMatch {
                    url: text.text[range].to_owned(),
                    start: cells.start,
                    end: cells.end,
                });
            }
        }
        None
    }

    /// The link to open for a click at `p`: its OSC 8 hyperlink, or else
    /// a URL in the text.
    pub fn link_at(&self, p: Point) -> Option<Link> {
        if let Some((id, link)) = self.hyperlink_at(p) {
            return Some(Link::Hyperlink {
                id,
                link: link.clone(),
            });
        }
        self.url_at(p).map(Link::Url)
    }
}

/// The byte ranges of the URLs in `text`, in order (see the [module
/// docs](self)): the same URLs a click finds with
/// [`Terminal::url_at`].
pub fn find_urls(text: &str) -> impl Iterator<Item = Range<usize>> {
    URL.find_iter(text)
        .map(|m| m.start()..m.start() + trim_url(m.as_str()).len())
}

/// `url` without trailing punctuation and unbalanced closing brackets.
fn trim_url(mut url: &str) -> &str {
    loop {
        let Some(last) = url.chars().next_back() else {
            return url;
        };
        let unbalanced = |open: char| {
            url.chars().filter(|&c| c == open).count() < url.chars().filter(|&c| c == last).count()
        };
        let trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' => true,
            ')' => unbalanced('('),
            ']' => unbalanced('['),
            _ => false,
        };
        if !trim {
            return url;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimming() {
        assert_eq!(trim_url("https://a.b/c."), "https://a.b/c");
        assert_eq!(trim_url("https://a.b/c)."), "https://a.b/c");
        assert_eq!(trim_url("https://a.b/c_(d)"), "https://a.b/c_(d)");
        assert_eq!(trim_url("https://a.b/c_(d))"), "https://a.b/c_(d)");
        assert_eq!(trim_url("https://a.b/[x]],"), "https://a.b/[x]");
        assert_eq!(trim_url("https://a.b/?q=1&r=2"), "https://a.b/?q=1&r=2");
        assert_eq!(trim_url("https://a.b/it's'"), "https://a.b/it's");
    }

    #[test]
    fn every_url_of_a_text() {
        let text = "a https://a.b/c, (see http://x.y/z_(1).) mailto: ftp://f.g/h.";
        let urls: Vec<&str> = find_urls(text).map(|r| &text[r]).collect();
        assert_eq!(urls, ["https://a.b/c", "http://x.y/z_(1)", "ftp://f.g/h"]);
        assert_eq!(find_urls("no links here").count(), 0);
        assert_eq!(find_urls("").count(), 0);
    }

    #[test]
    fn pattern_compiles() {
        assert!(URL.is_match("https://example.com"));
        assert!(!URL.is_match("example.com"));
    }
}
