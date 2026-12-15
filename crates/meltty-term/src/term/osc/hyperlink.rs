//! OSC 8 hyperlinks: `OSC 8 ; params ; URI ST` starts a link that the
//! following text is printed with, `OSC 8 ; ; ST` ends it. `params` is a
//! `:`-separated list of `key=value`; only `id` means something.

use std::sync::Arc;

use crate::cell::HyperlinkId;
#[cfg(test)]
use crate::hyperlink::HyperlinkTable;
use crate::hyperlink::{Hyperlink, MIN_GC_INTERVAL};
use crate::term::{Pen, Terminal};

/// Longest URI accepted, in bytes. Longer links are printed as plain
/// text, as the OSC 8 specification suggests.
const MAX_URI_BYTES: usize = 8192;
/// Longest `id=` value accepted, in bytes.
const MAX_ID_BYTES: usize = 256;

impl Terminal {
    /// OSC 8: start or end a hyperlink.
    pub(super) fn osc_hyperlink(&mut self, rest: &[u8]) {
        let Some(split) = rest.iter().position(|&b| b == b';') else {
            log::debug!("malformed OSC 8");
            return;
        };
        let (params, uri) = (&rest[..split], &rest[split + 1..]);
        let link = if uri.is_empty() {
            None
        } else {
            match parse_link(params, uri) {
                Some(link) => self.intern_hyperlink(link),
                None => {
                    log::debug!("ignoring malformed or overlong OSC 8 link");
                    None
                }
            }
        };
        self.cursor.pen.set_hyperlink(link);
    }

    /// Add `link` to the table, collecting garbage first when due, or
    /// when the table is full and enough links were added since the last
    /// collection to pay for scanning the grid again.
    fn intern_hyperlink(&mut self, link: Hyperlink) -> Option<HyperlinkId> {
        if self.hyperlinks.wants_gc() {
            self.collect_hyperlinks();
        }
        let id = match self.hyperlinks.insert(link.clone()) {
            None if self.hyperlinks.inserts_since_gc() >= MIN_GC_INTERVAL => {
                self.collect_hyperlinks();
                self.hyperlinks.insert(link)
            }
            id => id,
        };
        if id.is_none() {
            log::warn!("hyperlink table full, printing the link as text");
        }
        id
    }

    /// Free the hyperlinks no cell, pen or saved cursor refers to.
    pub(crate) fn collect_hyperlinks(&mut self) {
        let mut used = vec![false; self.hyperlinks.capacity()];
        let mut mark = |id: Option<HyperlinkId>| {
            if let Some(slot) = id.and_then(|id| used.get_mut(id.0 as usize)) {
                *slot = true;
            }
        };
        for grid in [&self.primary, &self.alternate] {
            for (_, row) in grid.lines() {
                for cell in &row.cells()[..row.occ.min(row.len())] {
                    if cell.extra.is_some() {
                        mark(cell.hyperlink());
                    }
                }
            }
        }
        mark(self.cursor.pen.hyperlink());
        for saved in [&self.saved_primary, &self.saved_alt].into_iter().flatten() {
            mark(saved.cursor.pen.hyperlink());
        }
        self.hyperlinks.retain(&used);
    }

    /// The hyperlink with `id` (from [`Cell::hyperlink`]), if it still
    /// exists.
    ///
    /// [`Cell::hyperlink`]: crate::Cell::hyperlink
    pub fn hyperlink(&self, id: HyperlinkId) -> Option<&Hyperlink> {
        self.hyperlinks.get(id)
    }

    /// The hyperlink table (for tests and diagnostics).
    #[cfg(test)]
    pub(crate) fn hyperlink_table(&self) -> &HyperlinkTable {
        &self.hyperlinks
    }
}

impl Pen {
    /// The hyperlink new text is printed with.
    pub(crate) fn hyperlink(&self) -> Option<HyperlinkId> {
        self.extra.as_deref().and_then(|e| e.hyperlink)
    }

    /// Set the hyperlink in the shared extra, dropping the extra when it
    /// becomes empty.
    pub(crate) fn set_hyperlink(&mut self, link: Option<HyperlinkId>) {
        if self.hyperlink() == link {
            return;
        }
        let extra = self.extra.get_or_insert_with(Default::default);
        Arc::make_mut(extra).hyperlink = link;
        if extra.is_empty() {
            self.extra = None;
        }
    }
}

/// Parse the parameters and URI of an opening OSC 8. `None` if the URI is
/// too long, not UTF-8 or contains control characters.
fn parse_link(params: &[u8], uri: &[u8]) -> Option<Hyperlink> {
    if uri.len() > MAX_URI_BYTES {
        return None;
    }
    let uri = std::str::from_utf8(uri).ok()?;
    if uri.chars().any(char::is_control) {
        return None;
    }
    let mut id = None;
    for param in params.split(|&b| b == b':') {
        if let Some(value) = param.strip_prefix(b"id=")
            && !value.is_empty()
            && value.len() <= MAX_ID_BYTES
        {
            id = std::str::from_utf8(value).ok().map(str::to_owned);
        }
    }
    Some(Hyperlink {
        uri: uri.to_owned(),
        id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TermSize, Terminal};

    fn uri_at(t: &Terminal, col: usize, row: usize) -> Option<String> {
        let cell = &t.grid().screen_row(row)?.cells()[col];
        Some(t.hyperlink(cell.hyperlink()?)?.uri.clone())
    }

    #[test]
    fn parse_params() {
        let l = parse_link(b"foo=bar:id=x1:baz", b"http://a").unwrap();
        assert_eq!(l.id.as_deref(), Some("x1"));
        assert_eq!(l.uri, "http://a");
        assert_eq!(parse_link(b"id=", b"u").unwrap().id, None);
        assert!(parse_link(b"", b"a\x01b").is_none());
        assert!(parse_link(b"", b"\xff").is_none());
        assert!(parse_link(b"", &vec![b'a'; MAX_URI_BYTES + 1]).is_none());
        let long_id = [&b"id="[..], &vec![b'i'; MAX_ID_BYTES + 1]].concat();
        assert_eq!(parse_link(&long_id, b"u").unwrap().id, None);
    }

    #[test]
    fn garbage_collection_frees_overwritten_links() {
        let mut t = Terminal::new(TermSize::new(20, 3), Default::default());
        for i in 0..5000 {
            t.advance(format!("\x1b]8;;http://x/{i}\x1b\\L\x1b]8;;\x1b\\\r").as_bytes());
        }
        // Only the last link is still on screen.
        assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("http://x/4999"));
        t.collect_hyperlinks();
        assert_eq!(t.hyperlink_table().len(), 1);
        assert!(
            t.hyperlink_table().capacity() <= 2048,
            "collections ran while printing: {}",
            t.hyperlink_table().capacity()
        );
    }

    #[test]
    fn a_full_table_collects_garbage_before_refusing() {
        use crate::hyperlink::MAX_HYPERLINK_BYTES;
        let mut t = Terminal::new(TermSize::new(20, 3), Default::default());
        let plain = |uri: &str| Hyperlink {
            uri: uri.to_owned(),
            id: None,
        };
        // 2000 links survive a collection, so the next one is far off.
        for _ in 0..2000 {
            t.hyperlinks.insert(plain("x"));
        }
        t.hyperlinks.retain(&[true; 2000]);
        // Fill the byte budget with links no cell uses.
        let big = "u".repeat((MAX_HYPERLINK_BYTES - 2000) / 2);
        t.hyperlinks.insert(plain(&big));
        t.hyperlinks.insert(plain(&big));
        for _ in 0..MIN_GC_INTERVAL {
            assert_eq!(t.hyperlinks.insert(plain("y")), None);
        }
        assert!(!t.hyperlinks.wants_gc());
        t.advance(b"\x1b]8;;http://new\x1b\\L");
        assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("http://new"));
        assert!(t.hyperlinks.bytes() < 100);
    }

    #[test]
    fn a_table_full_of_live_links_is_not_collected_on_every_link() {
        use crate::hyperlink::MAX_HYPERLINK_BYTES;
        // Every cell of a 64x32 screen links to its own longest URI: that
        // fills the byte budget exactly.
        let mut t = Terminal::new(TermSize::new(64, 32), Default::default());
        let cells = MAX_HYPERLINK_BYTES / MAX_URI_BYTES;
        assert_eq!(cells, 64 * 32);
        let mut input = Vec::new();
        for i in 0..cells {
            let uri = format!("{i:0width$}", width = MAX_URI_BYTES);
            input.extend_from_slice(format!("\x1b]8;;{uri}\x1b\\L").as_bytes());
        }
        t.advance(&input);
        assert_eq!(t.hyperlinks.bytes(), MAX_HYPERLINK_BYTES);
        // Further links do not fit, and since collecting frees nothing it
        // runs once per MIN_GC_INTERVAL of them, not for each.
        let mut most = 0;
        for _ in 0..3 * MIN_GC_INTERVAL {
            t.advance(b"\x1b]8;;http://x\x1b\\\x1b]8;;\x1b\\");
            assert_eq!(t.cursor.pen.hyperlink(), None);
            most = most.max(t.hyperlinks.inserts_since_gc());
        }
        assert_eq!(most, MIN_GC_INTERVAL - 1);
        assert_eq!(t.hyperlinks.len(), cells);
        assert_eq!(t.hyperlinks.bytes(), MAX_HYPERLINK_BYTES);
    }

    #[test]
    fn garbage_collection_keeps_links_in_history_and_pens() {
        let mut t = Terminal::new(TermSize::new(20, 3), Default::default());
        t.advance(b"\x1b]8;;http://old\x1b\\old\x1b]8;;\x1b\\\r\n\n\n\n");
        t.advance(b"\x1b]8;;http://saved\x1b\\\x1b7\x1b]8;;http://pen\x1b\\");
        t.collect_hyperlinks();
        assert_eq!(t.hyperlink_table().len(), 3);
        let old = t.grid().lines().next().unwrap().1.cells()[0].hyperlink();
        assert_eq!(t.hyperlink(old.unwrap()).unwrap().uri, "http://old");
        t.advance(b"\x1b]8;;\x1b\\\x1b8");
        assert_eq!(
            t.hyperlink(t.cursor.pen.hyperlink().unwrap()).unwrap().uri,
            "http://saved"
        );
    }
}
