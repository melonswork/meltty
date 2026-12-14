//! Terminal mode state that the encoders need.
//!
//! `meltty-term` owns and updates these values as the application sets
//! modes; the binary passes them to the encoders with each event.

use bitflags::bitflags;

bitflags! {
    /// kitty keyboard protocol progressive enhancement flags
    /// (`CSI > flags u`). See
    /// <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct KittyKeyboardFlags: u8 {
        /// 0b1: disambiguate escape codes.
        const DISAMBIGUATE_ESCAPE_CODES = 1;
        /// 0b10: report event types (press/repeat/release).
        const REPORT_EVENT_TYPES = 2;
        /// 0b100: report alternate keys (shifted, base layout).
        const REPORT_ALTERNATE_KEYS = 4;
        /// 0b1000: report all keys as escape codes.
        const REPORT_ALL_KEYS_AS_ESCAPE_CODES = 8;
        /// 0b10000: report associated text.
        const REPORT_ASSOCIATED_TEXT = 16;
    }
}

/// Keyboard-related terminal modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyboardModes {
    /// Active kitty keyboard flags (top of the terminal's flag stack).
    pub kitty: KittyKeyboardFlags,
    /// DECCKM: cursor keys send `ESC O x` instead of `ESC [ x`.
    pub app_cursor: bool,
    /// DECKPAM/DECKPNM: keypad sends application sequences.
    pub app_keypad: bool,
    /// xterm modifyOtherKeys level (0, 1 or 2), set by `CSI > 4 ; n m`.
    pub modify_other_keys: u8,
    /// DECBKM: Backspace sends BS (0x08) instead of DEL (0x7f).
    pub backarrow_sends_bs: bool,
    /// Alt/Meta prefixes the key with ESC (xterm `altSendsEscape`).
    pub alt_sends_escape: bool,
}

impl Default for KeyboardModes {
    fn default() -> Self {
        KeyboardModes {
            kitty: KittyKeyboardFlags::empty(),
            app_cursor: false,
            app_keypad: false,
            modify_other_keys: 0,
            backarrow_sends_bs: false,
            alt_sends_escape: true,
        }
    }
}

/// Which mouse events the application asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MouseProtocol {
    /// No reporting; the terminal handles the mouse itself.
    #[default]
    Off,
    /// Mode 9: button presses only.
    X10,
    /// Mode 1000: presses and releases.
    Normal,
    /// Mode 1002: plus motion while a button is held.
    ButtonEvent,
    /// Mode 1003: all motion.
    AnyEvent,
}

/// How mouse reports are encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MouseEncoding {
    /// `CSI M Cb Cx Cy` with single bytes (coordinates ≤ 223).
    #[default]
    Default,
    /// Mode 1005: UTF-8 encoded coordinates.
    Utf8,
    /// Mode 1006: `CSI < b ; x ; y M/m`.
    Sgr,
    /// Mode 1015: `CSI b ; x ; y M`.
    Urxvt,
    /// Mode 1016: SGR with pixel coordinates.
    SgrPixels,
}

/// Mouse-related terminal modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct MouseModes {
    /// Requested event set.
    pub protocol: MouseProtocol,
    /// Requested encoding.
    pub encoding: MouseEncoding,
    /// Mode 1007: in the alternate screen, wheel sends cursor up/down keys.
    pub alternate_scroll: bool,
}
