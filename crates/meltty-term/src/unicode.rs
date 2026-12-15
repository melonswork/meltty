//! Character widths and grapheme cluster decisions.
//!
//! With grapheme clustering (mode 2027, on by default) text is split into
//! cells the way kitty does
//! (<https://sw.kovidgoyal.net/kitty/text-sizing-protocol/#the-algorithm-for-splitting-text-into-cells>):
//!
//! - UAX #29 extended grapheme segmentation decides whether a code point
//!   starts a new cell; if not, it joins the previous cell.
//! - A zero-width code point at a boundary also joins the previous cell;
//!   with no previous cell it is dropped.
//! - A cell's width is the width of its first code point (regional
//!   indicators are 2), except that VS16 widens a narrow emoji
//!   presentation base and VS15 narrows a wide text presentation base.
//!
//! Without clustering, every code point with a non-zero `wcwidth` starts a
//! new cell and zero-width ones are combined into the previous cell
//! (traditional xterm behaviour).

use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// VARIATION SELECTOR-15 (text presentation).
pub(crate) const VS15: char = '\u{FE0E}';
/// VARIATION SELECTOR-16 (emoji presentation).
pub(crate) const VS16: char = '\u{FE0F}';

/// Width of `c` as the first code point of a cell: `None` for code points
/// that are never printed (C1 controls), otherwise 0, 1 or 2.
#[inline]
pub(crate) fn char_width(c: char, clustering: bool) -> Option<usize> {
    if clustering && is_regional_indicator(c) {
        return Some(2);
    }
    c.width().map(|w| w.min(2))
}

/// `true` for regional indicators (flag halves), which pair up into
/// clusters.
#[inline]
pub(crate) fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// Code points between any two of which there is always a cluster
/// boundary, so the full segmentation can be skipped: ones that certainly
/// have `Grapheme_Cluster_Break` `Other` or `Control`, are not
/// `Extended_Pictographic`, not `Prepend` and not an Indic conjunct
/// consonant, plus precomposed Hangul syllables (LV/LVT, which only join
/// following V/T jamo). Covers Latin, Greek, Cyrillic, CJK, kana, Hangul,
/// box drawing and the private use area.
#[inline]
fn is_simple(c: char) -> bool {
    matches!(c as u32,
        0x20..=0x7E
        | 0xA0..=0xA8
        | 0xAA..=0xAD
        | 0xAF..=0x2FF
        | 0x370..=0x482
        | 0x48A..=0x52F
        | 0x2010..=0x2027
        | 0x2030..=0x203B
        | 0x2500..=0x259F
        | 0x2800..=0x28FF
        | 0x3000..=0x3029
        | 0x3031..=0x303C
        | 0x3041..=0x3096
        | 0x309B..=0x30FF
        | 0x3105..=0x312F
        | 0x3131..=0x318E
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xAC00..=0xD7A3
        | 0xE000..=0xF8FF
        | 0xF900..=0xFAFF
        | 0xFF01..=0xFF9D
        | 0x20000..=0x3FFFD
    )
}

/// Whether `c` continues the grapheme cluster `base` + `tail` (the text of
/// the previous cell) rather than starting a new one.
pub(crate) fn extends_cluster(base: char, tail: &str, c: char) -> bool {
    let last = tail.chars().next_back().unwrap_or(base);
    if is_simple(c) && is_simple(last) {
        return false;
    }
    // Segment the virtual text `base tail c` in chunks, handing the
    // cursor the tail and then the base only if it asks for context.
    let mut base_buf = [0u8; 4];
    let base = &*base.encode_utf8(&mut base_buf);
    let mut c_buf = [0u8; 4];
    let c = &*c.encode_utf8(&mut c_buf);
    let tail_start = base.len();
    let pos = tail_start + tail.len();
    let mut cursor = GraphemeCursor::new(pos, pos + c.len(), true);
    // At most two context requests: the tail, then the base.
    for _ in 0..3 {
        match cursor.is_boundary(c, pos) {
            Ok(boundary) => return !boundary,
            Err(GraphemeIncomplete::PreContext(end)) if end == pos && !tail.is_empty() => {
                cursor.provide_context(tail, tail_start);
            }
            Err(GraphemeIncomplete::PreContext(end)) if end == tail_start => {
                cursor.provide_context(base, 0);
            }
            Err(_) => return false,
        }
    }
    false
}

/// Width of `base` followed by variation selector `vs`, per Unicode emoji
/// presentation rules (2 for valid emoji presentation sequences, 1 for
/// text presentation sequences of wide emoji).
pub(crate) fn presentation_width(base: char, vs: char) -> usize {
    let mut buf = [0u8; 8];
    let n = base.encode_utf8(&mut buf).len();
    let m = vs.encode_utf8(&mut buf[n..]).len();
    std::str::from_utf8(&buf[..n + m]).map_or(1, UnicodeWidthStr::width)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joins(prev: &str, c: char) -> bool {
        let mut chars = prev.chars();
        let base = chars.next().expect("non-empty");
        extends_cluster(base, chars.as_str(), c)
    }

    #[test]
    fn widths() {
        assert_eq!(char_width('a', true), Some(1));
        assert_eq!(char_width('漢', true), Some(2));
        assert_eq!(char_width('\u{301}', true), Some(0));
        assert_eq!(char_width('\u{200D}', true), Some(0));
        assert_eq!(char_width('👍', true), Some(2));
        assert_eq!(char_width('\u{9b}', true), None, "C1 control");
        assert_eq!(char_width('\u{1F1F5}', true), Some(2), "regional indicator");
        assert_eq!(char_width('\u{1F1F5}', false), Some(1));
        assert_eq!(char_width('\u{17D8}', true), Some(2), "capped at 2");
    }

    #[test]
    fn simple_scripts_never_join() {
        assert!(!joins("a", 'b'));
        assert!(!joins("漢", '字'));
        assert!(!joins("ż", 'ó'));
        assert!(!joins("─", '│'));
    }

    #[test]
    fn combining_marks_join() {
        assert!(joins("e", '\u{301}'));
        assert!(joins("e\u{301}", '\u{323}'));
        assert!(!joins("e\u{301}", 'x'));
    }

    #[test]
    fn emoji_sequences_join() {
        // ZWJ sequence: 👨‍👩‍👧
        assert!(joins("👨", '\u{200D}'));
        assert!(joins("👨\u{200D}", '👩'));
        assert!(!joins("a\u{200D}", 'b'), "ZWJ between letters");
        // Skin tone modifier.
        assert!(joins("👍", '\u{1F3FD}'));
        // Variation selector.
        assert!(joins("❤", VS16));
        assert!(!joins("❤\u{FE0F}", '❤'));
    }

    #[test]
    fn regional_indicator_pairs() {
        let p = '\u{1F1F5}';
        let l = '\u{1F1F1}';
        assert!(joins(&p.to_string(), l));
        let flag: String = [p, l].into_iter().collect();
        assert!(!joins(&flag, p), "third indicator starts a new flag");
    }

    #[test]
    fn hangul_jamo_join() {
        // ᄀ (L) + ᅡ (V) + ᆨ (T)
        assert!(joins("\u{1100}", '\u{1161}'));
        assert!(joins("\u{1100}\u{1161}", '\u{11A8}'));
        assert!(!joins("가", '나'));
        assert!(!joins("a", '가'));
        assert!(!joins("가", 'a'));
        // Syllable LV + T jamo.
        assert!(joins("가", '\u{11A8}'));
        // L jamo + syllable.
        assert!(joins("\u{1100}", '가'));
    }

    #[test]
    fn spacing_marks_join() {
        // Devanagari KA + vowel sign I.
        assert!(joins("क", '\u{93F}'));
    }

    #[test]
    fn kitty_placeholder_diacritics_join() {
        assert!(joins("\u{10EEEE}", '\u{305}'));
        assert!(joins("\u{10EEEE}\u{305}", '\u{30D}'));
        assert!(!joins("\u{10EEEE}\u{305}", '\u{10EEEE}'));
    }

    #[test]
    fn regional_indicators_count_through_the_tail() {
        // The cursor needs the whole run of indicators to pair them.
        let p = '\u{1F1F5}';
        let pair: String = [p, p].into_iter().collect();
        assert!(!joins(&pair, p));
        let one: String = [p].into_iter().collect();
        assert!(joins(&one, p));
    }

    #[test]
    fn emoji_zwj_sequence_with_modifiers() {
        // 👩🏽‍💻: modifier, ZWJ, then the second pictograph joins.
        assert!(joins("👩\u{1F3FD}\u{200D}", '💻'));
        assert!(!joins("👩\u{1F3FD}", '💻'));
    }

    #[test]
    fn indic_conjunct_joins() {
        // Devanagari KA + VIRAMA + SSA (conjunct क्ष).
        assert!(joins("क\u{94D}", 'ष'));
    }

    #[test]
    fn long_cluster_context_does_not_panic() {
        let tail: String = std::iter::repeat_n('\u{301}', 200).collect();
        assert!(extends_cluster('e', &tail, '\u{301}'));
    }

    #[test]
    fn presentation_widths() {
        assert_eq!(presentation_width('❤', VS16), 2);
        assert_eq!(presentation_width('1', VS16), 2, "keycap base");
        assert_eq!(presentation_width('a', VS16), 1, "not an emoji");
        assert_eq!(presentation_width('⌚', VS15), 1);
        assert_eq!(presentation_width('漢', VS15), 2);
    }
}
