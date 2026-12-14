//! Key and mouse event model and encoding for meltty.
//!
//! - [`key`]: the platform-independent key event model and keybinding
//!   combos (`"cmd+shift+d"`), shared by config and the binary.
//! - [`modes`]: terminal mode state the encoders consume.
//! - [`keyboard`]: key events and committed text → bytes for the PTY
//!   ([`encode_key`], [`encode_text`]), legacy xterm and kitty protocol.
//! - [`mouse`]: mouse events → xterm mouse reports ([`encode_mouse`]) and
//!   wheel → cursor keys for alternate scroll ([`encode_alternate_scroll`]).
//! - [`paste`]: clipboard text → bytes, with bracketed paste and its
//!   sanitising ([`encode_paste`], [`paste_danger`]).
//! - [`focus`]: focus in/out reports ([`encode_focus`]).
//!
//! All encoders append to a caller-provided `Vec<u8>` and never allocate
//! otherwise, so one buffer can be reused for every event.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

pub mod focus;
pub mod key;
pub mod keyboard;
pub mod modes;
pub mod mouse;
pub mod paste;
mod write;

pub use focus::{FOCUS_IN, FOCUS_OUT, encode_focus};
pub use key::{Key, KeyCombo, KeyComboError, KeyEvent, KeyLocation, KeyState, Modifiers, NamedKey};
pub use keyboard::{encode_key, encode_text};
pub use modes::{KeyboardModes, KittyKeyboardFlags, MouseEncoding, MouseModes, MouseProtocol};
pub use mouse::{
    MouseAction, MouseButton, MouseEvent, encode_alternate_scroll, encode_mouse,
    uses_alternate_scroll,
};
pub use paste::{
    BRACKETED_PASTE_END, BRACKETED_PASTE_START, PasteDanger, encode_paste, paste_danger,
};
