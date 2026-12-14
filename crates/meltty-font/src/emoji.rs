//! Emoji presentation: whether a character or grapheme cluster should be
//! drawn as a colour emoji or as text (Unicode TR 51).

use unicode_properties::{EmojiStatus, UnicodeEmoji};

const VS15: char = '\u{FE0E}';
const VS16: char = '\u{FE0F}';
const ZWJ: char = '\u{200D}';
const KEYCAP: char = '\u{20E3}';

/// Whether `ch` on its own defaults to emoji presentation
/// (`Emoji_Presentation=Yes`), e.g. 😀 but not ❤ or ☺.
pub(crate) fn char_wants_emoji(ch: char) -> bool {
    if ch.is_ascii() {
        return false;
    }
    matches!(
        ch.emoji_status(),
        EmojiStatus::EmojiPresentation
            | EmojiStatus::EmojiPresentationAndModifierBase
            | EmojiStatus::EmojiPresentationAndEmojiComponent
            | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent
    )
}

/// Whether a grapheme cluster asks for emoji presentation: a VS16
/// selector, a keycap or ZWJ sequence of emoji, a skin tone modifier, a
/// flag, or a first character that defaults to emoji presentation. VS15
/// forces text presentation.
pub(crate) fn cluster_wants_emoji(cluster: &str) -> bool {
    let mut chars = cluster.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let mut wants = char_wants_emoji(first);
    let first_is_emoji = first.is_emoji_char();
    for ch in chars {
        match ch {
            VS15 => return false,
            VS16 if first_is_emoji => wants = true,
            KEYCAP if first_is_emoji => wants = true,
            ZWJ if first_is_emoji => wants = true,
            '\u{1F3FB}'..='\u{1F3FF}' if first_is_emoji => wants = true,
            _ => {}
        }
    }
    wants
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_presentation() {
        for ch in ['😀', '🚀', '🇵', '⌚'] {
            assert!(char_wants_emoji(ch), "{ch}");
        }
        for ch in ['a', '#', '1', '❤', '☺', '©', '中', '─', '\u{E0B0}'] {
            assert!(!char_wants_emoji(ch), "{ch}");
        }
    }

    #[test]
    fn cluster_presentation() {
        for s in [
            "😀",
            "❤\u{FE0F}",
            "1\u{FE0F}\u{20E3}",
            "#\u{20E3}",
            "👍🏽",
            "🇵🇱",
            "👨\u{200D}👩\u{200D}👧",
            "🏳\u{FE0F}\u{200D}🌈",
        ] {
            assert!(cluster_wants_emoji(s), "{s:?}");
        }
        for s in ["", "a", "e\u{301}", "❤", "😀\u{FE0E}", "a\u{FE0F}", "中"] {
            assert!(!cluster_wants_emoji(s), "{s:?}");
        }
    }
}
