//! Emoji presentation: whether a character or grapheme cluster should be
//! drawn as a colour emoji or as text (Unicode TR 51).

use unicode_properties::{EmojiStatus, UnicodeEmoji};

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
}
