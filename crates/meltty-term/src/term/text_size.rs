//! The kitty text sizing protocol: `OSC 66 ; metadata ; text ST`
//! (<https://sw.kovidgoyal.net/kitty/text-sizing-protocol/>).
//!
//! The metadata is a `:`-separated list of `key=value` pairs:
//!
//! | key | value | meaning |
//! | --- | --- | --- |
//! | `s` | 1–7 (1) | scale: the text is drawn in a block `s` rows tall |
//! | `w` | 0–7 (0) | width in scaled cells; 0: as wide as the text |
//! | `n`, `d` | 0–15 (0) | fractional scale `n / d` on top of `s` (if `n < d`) |
//! | `v` | 0–2 (0) | vertical alignment of fractionally scaled text |
//! | `h` | 0–2 (0) | horizontal alignment of fractionally scaled text |
//!
//! With `w > 0` the whole text becomes one multicell character `s × w`
//! columns wide and `s` rows tall. With `w = 0` the text is split into
//! cells as normal text would be, and every cell becomes a character of
//! `s × s` (or `2s × s` for wide characters) cells. The cursor moves past
//! the character on its first row. Like kitty, an unknown key or a
//! malformed value makes the whole command ignored, out-of-range values
//! are clamped, and text longer than 4096 bytes is refused.
//!
//! Drawing part of a character (keys `x`, `y`, `c`, `r`, added in
//! version 1.0 of the protocol) is not supported: such commands are
//! ignored, so the protocol's detection of that feature (the cursor does
//! not move) reports it as missing.

use std::sync::Arc;

use super::{Terminal, grid_mut};
use crate::cell::{Cell, CellExtra, MAX_GRAPHEME_TAIL, Multicell};
use crate::modes::TermModes;
use crate::unicode::{self, VS15, VS16};

/// Longest text of one command, in bytes (the protocol's limit).
pub(crate) const MAX_TEXT_BYTES: usize = 4096;

/// The parsed metadata, unclamped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Metadata {
    scale: u32,
    width: u32,
    numerator: u32,
    denominator: u32,
    vertical: u32,
    horizontal: u32,
}

impl Metadata {
    /// The multicell data of the character's top-left cell, values
    /// clamped like kitty does.
    fn multicell(&self) -> Multicell {
        let small = |v: u32, max: u32| u8::try_from(v.min(max)).unwrap_or(0);
        let align = |v: u32| if v <= 2 { small(v, 2) } else { 0 };
        Multicell {
            scale: small(self.scale.max(1), 7),
            width: small(self.width, 7),
            numerator: small(self.numerator, 15),
            denominator: small(self.denominator, 15),
            vertical_align: align(self.vertical),
            horizontal_align: align(self.horizontal),
            x: 0,
            y: 0,
            explicit_width: self.width > 0,
        }
    }
}

/// Parse `key=value[:key=value…]`. Spaces around keys and values are
/// ignored; `None` for an unknown key or a value that is not a number.
fn parse_metadata(meta: &[u8]) -> Option<Metadata> {
    let mut md = Metadata::default();
    for item in meta.split(|&b| b == b':') {
        let item = item.trim_ascii();
        if item.is_empty() {
            continue;
        }
        let eq = item.iter().position(|&b| b == b'=')?;
        let key = item[..eq].trim_ascii();
        let value = item[eq + 1..].trim_ascii();
        if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
            return None;
        }
        // Saturates: anything this large is clamped later anyway.
        let value = value.iter().fold(0u32, |acc, &d| {
            acc.saturating_mul(10).saturating_add(u32::from(d - b'0'))
        });
        let field = match key {
            b"s" => &mut md.scale,
            b"w" => &mut md.width,
            b"n" => &mut md.numerator,
            b"d" => &mut md.denominator,
            b"v" => &mut md.vertical,
            b"h" => &mut md.horizontal,
            _ => return None,
        };
        *field = value;
    }
    Some(md)
}

/// Width in cells (1 or 2) of a grapheme cluster `first` + `tail`, as
/// normal text would get: the first code point's width, changed by a
/// variation selector right after it.
fn cluster_width(first: char, tail: &str) -> u8 {
    let w = unicode::char_width(first, true).unwrap_or(1).clamp(1, 2);
    let w = match tail.chars().next() {
        Some(VS16) if w == 1 && unicode::presentation_width(first, VS16) == 2 => 2,
        Some(VS15) if w == 2 && unicode::presentation_width(first, VS15) == 1 => 1,
        _ => w,
    };
    u8::try_from(w).unwrap_or(1)
}

/// `true` for C0 and C1 controls and DEL, which the text cannot contain.
fn is_control(c: char) -> bool {
    c < ' ' || ('\u{7f}'..='\u{9f}').contains(&c)
}

impl Terminal {
    /// Handle `OSC 66 ; payload` (`payload` is everything after `66;`).
    pub(crate) fn text_size(&mut self, payload: &[u8]) {
        let Some(sep) = payload.iter().position(|&b| b == b';') else {
            log::debug!("OSC 66 without text");
            return;
        };
        let (meta, text) = (&payload[..sep], &payload[sep + 1..]);
        if text.len() > MAX_TEXT_BYTES {
            log::debug!("OSC 66 text of {} bytes ignored", text.len());
            return;
        }
        let Some(md) = parse_metadata(meta) else {
            log::debug!(
                "malformed OSC 66 metadata {:?}",
                String::from_utf8_lossy(meta)
            );
            return;
        };
        let base = md.multicell();
        let text = String::from_utf8_lossy(text);
        let mut chars = text.chars().filter(|&c| !is_control(c));
        if base.width > 0 {
            // All the text goes into one character.
            let Some(first) = chars.next() else {
                return;
            };
            let mut tail = String::new();
            for c in chars {
                if tail.len() + c.len_utf8() > MAX_GRAPHEME_TAIL {
                    break;
                }
                tail.push(c);
            }
            self.draw_multicell(base, first, &tail);
            return;
        }
        // Split into cells as normal text (with grapheme clustering),
        // one character per cell.
        let mut cluster = String::new();
        for c in chars {
            let Some(width) = unicode::char_width(c, true) else {
                continue;
            };
            if let Some(first) = cluster.chars().next() {
                let tail = &cluster[first.len_utf8()..];
                if width == 0 || unicode::extends_cluster(first, tail, c) {
                    if tail.len() + c.len_utf8() <= MAX_GRAPHEME_TAIL {
                        cluster.push(c);
                    }
                    continue;
                }
                self.draw_cluster(base, &cluster);
                cluster.clear();
            }
            // A zero-width code point with nothing to attach to is dropped.
            if width > 0 {
                cluster.push(c);
            }
        }
        if !cluster.is_empty() {
            self.draw_cluster(base, &cluster);
        }
    }

    /// Draw one grapheme cluster as a character of its natural width.
    fn draw_cluster(&mut self, base: Multicell, cluster: &str) {
        let Some(first) = cluster.chars().next() else {
            return;
        };
        let tail = &cluster[first.len_utf8()..];
        let width = cluster_width(first, tail);
        self.draw_multicell(Multicell { width, ..base }, first, tail);
    }

    /// Draw the multicell character `first` + `tail` described by `m` at
    /// the cursor, following the protocol's wrapping and overwriting
    /// rules, and move the cursor past it on its first row.
    pub(crate) fn draw_multicell(&mut self, m: Multicell, first: char, tail: &str) {
        let (width, height) = (m.cols(), m.rows());
        // A character larger than the screen (or the scroll region) is
        // discarded.
        if width > self.cols() || height > self.scroll_bottom + 1 - self.scroll_top {
            return;
        }
        self.make_room(width);
        // Room below the cursor row: scroll the region up, or move up when
        // below it (which cannot scroll).
        if height > 1 {
            if self.cursor.y <= self.scroll_bottom {
                let available = self.scroll_bottom + 1 - self.cursor.y;
                if height > available {
                    let extra = height - available;
                    self.scroll_region_up(extra);
                    self.cursor.y -= extra;
                }
            } else {
                let available = self.rows() - self.cursor.y;
                if height > available {
                    self.cursor.y -= height - available;
                }
            }
        }
        let (x, top) = (self.cursor.x, self.cursor.y);
        let limit = self.right_limit();
        if self.modes.contains(TermModes::INSERT) {
            let end = limit.max(x + width);
            let blank = self.cursor.pen.blank();
            for y in top..top + height {
                self.multicell_before_shift(y, x..end, &[x, end - width, end]);
                grid_mut!(self)
                    .row_mut(y)
                    .insert_cells(x, width, end, &blank);
            }
        }
        let pen = &self.cursor.pen;
        let mut extra = pen.extra.as_deref().cloned().unwrap_or_default();
        extra.grapheme_tail.clear();
        extra.grapheme_tail.push_str(tail);
        let template = Cell {
            c: first,
            extra: None,
            ..pen.cell(first)
        };
        let grid = grid_mut!(self);
        grid.set_has_multicell();
        for by in 0..height {
            let y = top + by;
            grid.nuke_multicell_in(y, x..x + width, |_| true);
            let row = grid.row_written(y);
            row.split_wide_at(x);
            row.split_wide_at(x + width);
            row.multicell = true;
            for (bx, cell) in row.cells_mut_range(x..x + width).iter_mut().enumerate() {
                let extra = CellExtra {
                    multicell: Some(m.at(bx, by)),
                    ..extra.clone()
                };
                *cell = Cell {
                    extra: Some(Arc::new(extra)),
                    ..template.clone()
                };
            }
        }
        let end = x + width;
        if end >= self.cols() || end == limit {
            self.cursor.x = end - 1;
            self.cursor.pending_wrap = true;
        } else {
            self.cursor.x = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata() {
        let md = parse_metadata(b"s=2:w=3:n=1:d=2:v=1:h=2").expect("valid");
        assert_eq!(
            md,
            Metadata {
                scale: 2,
                width: 3,
                numerator: 1,
                denominator: 2,
                vertical: 1,
                horizontal: 2,
            }
        );
        assert_eq!(parse_metadata(b""), Some(Metadata::default()));
        assert_eq!(
            parse_metadata(b" s = 3 : w=1 :").map(|m| (m.scale, m.width)),
            Some((3, 1)),
            "spaces are for clarity only"
        );
        assert_eq!(parse_metadata(b"q=1"), None, "unknown key");
        assert_eq!(parse_metadata(b"s"), None, "no value");
        assert_eq!(parse_metadata(b"s="), None, "empty value");
        assert_eq!(parse_metadata(b"s=-1"), None, "negative");
        assert_eq!(parse_metadata(b"s=2x"), None, "garbage");
        assert_eq!(parse_metadata(b"ss=2"), None, "long key");
        assert_eq!(
            parse_metadata(b"s=99999999999999999999").map(|m| m.scale),
            Some(u32::MAX),
            "saturates"
        );
    }

    #[test]
    fn values_are_clamped() {
        let m = parse_metadata(b"s=9:w=8:n=20:d=30:v=3:h=7")
            .expect("valid")
            .multicell();
        assert_eq!(
            (m.scale, m.width, m.numerator, m.denominator),
            (7, 7, 15, 15)
        );
        assert_eq!((m.vertical_align, m.horizontal_align), (0, 0));
        assert!(m.explicit_width);
        let m = parse_metadata(b"s=0").expect("valid").multicell();
        assert_eq!((m.scale, m.width), (1, 0));
        assert!(!m.explicit_width);
    }

    #[test]
    fn cluster_widths() {
        assert_eq!(cluster_width('a', ""), 1);
        assert_eq!(cluster_width('漢', ""), 2);
        assert_eq!(cluster_width('❤', "\u{FE0F}"), 2);
        assert_eq!(cluster_width('⌚', "\u{FE0E}"), 1);
        assert_eq!(cluster_width('e', "\u{301}"), 1);
        assert_eq!(cluster_width('\u{1F1F5}', "\u{1F1F1}"), 2);
    }
}
