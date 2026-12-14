//! Key and mouse event model and encoding for meltty.
//!
//! - [`key`]: the platform-independent key event model and keybinding
//!   combos (`"cmd+shift+d"`), shared by config and the binary.
//! - [`modes`]: terminal mode state the encoders consume.
//!
//! See `docs/ARCHITECTURE.md` for this crate's responsibilities.

pub mod key;
pub mod modes;

pub use key::{Key, KeyCombo, KeyComboError, KeyEvent, KeyLocation, KeyState, Modifiers, NamedKey};
pub use modes::{KeyboardModes, KittyKeyboardFlags, MouseEncoding, MouseModes, MouseProtocol};
