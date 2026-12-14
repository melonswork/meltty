//! Terminal modes that are not keyboard or mouse modes.
//!
//! Keyboard and mouse modes use the types from `meltty-input`
//! ([`KeyboardModes`](meltty_input::KeyboardModes),
//! [`MouseModes`](meltty_input::MouseModes)), which the encoders consume
//! directly.

use bitflags::bitflags;

bitflags! {
    /// Boolean terminal modes (SM/RM and DECSET/DECRST).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct TermModes: u32 {
        /// IRM (SM 4): printing inserts instead of overwriting.
        const INSERT = 1 << 0;
        /// LNM (SM 20): LF, VT and FF also do a carriage return.
        const LINE_FEED_NEW_LINE = 1 << 1;
        /// DECOM (?6): cursor addressing is relative to the margins.
        const ORIGIN = 1 << 2;
        /// DECAWM (?7): wrap at the right margin.
        const AUTOWRAP = 1 << 3;
        /// DECSCNM (?5): reverse video for the whole screen.
        const REVERSE_VIDEO = 1 << 4;
        /// DECTCEM (?25): the cursor is visible.
        const SHOW_CURSOR = 1 << 5;
        /// DECLRMM (?69): left/right margins (DECSLRM) are enabled.
        const LEFT_RIGHT_MARGINS = 1 << 6;
        /// ?1004: report focus in/out.
        const FOCUS_REPORTING = 1 << 7;
        /// ?2004: bracketed paste.
        const BRACKETED_PASTE = 1 << 8;
        /// ?2026: synchronized output (an update is in progress).
        const SYNCHRONIZED_OUTPUT = 1 << 9;
        /// ?2027: grapheme cluster segmentation for cell widths.
        const GRAPHEME_CLUSTERING = 1 << 10;
        /// ?2031: report colour scheme (dark/light) changes.
        const COLOR_SCHEME_REPORTS = 1 << 11;
        /// ?2048: in-band window resize notifications.
        const IN_BAND_RESIZE = 1 << 12;
        /// The alternate screen is active (?47, ?1047, ?1049). Read-only.
        const ALTERNATE_SCREEN = 1 << 13;
    }
}

/// The desktop colour scheme, reported to applications that enable mode
/// 2031 or ask with `CSI ? 996 n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColorScheme {
    /// Dark background.
    #[default]
    Dark,
    /// Light background.
    Light,
}
