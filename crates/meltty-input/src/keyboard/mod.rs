//! Key event → bytes for the PTY.
//!
//! [`encode_key`] turns a [`KeyEvent`] that was not consumed by a keybinding
//! into the bytes the application in the terminal expects, according to the
//! terminal's [`KeyboardModes`].
//!
//! # Contract for the caller
//!
//! - `text` is the text the key inserts with all modifiers applied, exactly
//!   as the windowing system reports it. The encoders only use it when the
//!   key is *text producing*: it is non-empty, contains no control
//!   characters, and no modifier other than Shift (and the lock states) is
//!   held. Otherwise the key, `shifted` and `base_layout` fields are used.
//! - `Modifiers::ALT` means a real Alt/Meta key. On macOS, when Option is not
//!   configured to act as Alt and composed the key's character, clear `ALT`
//!   before encoding: the character Option composed is in `text` and is
//!   then sent as is.
//! - Dead-key presses and IME composition must not be encoded; send the
//!   committed text with [`encode_text`] instead.
//! - For modifier keys (Shift, Control, …) `mods` is the modifier state
//!   *after* the event. The encoder sets the key's own bit on press and
//!   repeat; on release the caller must already have cleared it (unless the
//!   other key of the pair is still held).
//! - Keypad keys carry [`KeyLocation::Numpad`]: digits and operators as
//!   [`Key::Char`] (Num Lock on), navigation keys as [`Key::Named`]
//!   (Num Lock off), Enter as [`NamedKey::Enter`].
//!
//! # Legacy encoding (no kitty flags)
//!
//! This follows xterm with its default resources, so that `TERM=xterm-256color`
//! terminfo matches what is sent:
//!
//! - Text producing keys send their text as UTF-8.
//! - Ctrl applies the X11 `XLookupString` rule to the character the key
//!   produces (Shift applied): `@`–`~` and space map to `c & 0x1f`
//!   (so `ctrl+space`, `ctrl+@` and ``ctrl+` `` send NUL, `ctrl+[` ESC,
//!   `ctrl+\` FS, `ctrl+]` GS, `ctrl+^`/`ctrl+~` RS, `ctrl+_` US), the digits
//!   `2`–`8` map to NUL, ESC, FS, GS, RS, US, DEL, `ctrl+/` sends US and
//!   (an xterm addition) `ctrl+?` DEL. Other characters are sent unchanged
//!   (`ctrl+1` sends `1`). Non-ASCII keys use the US-layout key at the same
//!   position (`base_layout`), so `ctrl+с` on a Cyrillic layout sends ETX.
//! - Alt prefixes ESC when `alt_sends_escape` is set, and is ignored
//!   otherwise.
//! - Super, Hyper and Meta have no legacy encoding: such character keys and
//!   Enter/Tab/Backspace/Escape send nothing (cursor and function keys
//!   carry them in the modifier parameter).
//! - Enter sends CR, Tab TAB (Shift+Tab `CSI Z`), Escape ESC, Backspace DEL
//!   (BS with DECBKM; Ctrl inverts it).
//! - Cursor keys, Home, End and Begin send `CSI x`, or `SS3 x` with DECCKM;
//!   with modifiers `CSI 1 ; m x`. Insert, Delete, PageUp, PageDown, Menu and
//!   F5–F35 send `CSI n ~` / `CSI n ; m ~` with xterm's numbers, F1–F4 send
//!   `SS3 P`–`SS3 S` or `CSI 1 ; m P`–`S`. The modifier parameter `m` is
//!   1 + Shift 1 + Alt 2 + Ctrl 4 + Super 8 + Hyper 16 + Meta 32.
//! - Keypad digits and operators send their character, or with DECKPAM (and
//!   Num Lock not reported as on, which xterm treats as an override)
//!   `SS3 p`…`SS3 y`, `SS3 j k l m n o X` and `SS3 M` for Enter; with
//!   modifiers `ESC O m x`.
//! - Lock keys, Print Screen, Pause, media keys and modifier keys send
//!   nothing.
//!
//! # modifyOtherKeys
//!
//! With `modify_other_keys` 1 or 2 (higher values act as 2), modified
//! character keys, Enter, Tab, Escape and (level 2 only) Backspace are sent
//! as `CSI 27 ; m ; code ~`, where `code` is the character the key produces
//! (Shift applied; the US-layout key for non-ASCII keys with Ctrl, Alt or
//! Super) and `m` the modifier parameter above. Which combinations are
//! encoded follows xterm's `ModifyOtherKeys` and is checked against xterm's
//! published US table:
//!
//! - Level 2 encodes every modified key except Shift with a key that does
//!   not produce `@`–`~` or space (Shift+1 still sends `!`).
//! - Level 1 also leaves alone Ctrl or Shift with a letter, Ctrl (and Shift)
//!   with keys that have a control-character mapping (`ctrl+[`, `ctrl+2`),
//!   Shift with printable keys, Shift+Tab and Backspace.
//! - With `alt_sends_escape`, Alt alone never makes a key "modified" (it
//!   adds the ESC prefix instead); when other modifiers do, Alt is still
//!   included in `m`. Super, Hyper and Meta are encoded too.
//!
//! # Kitty keyboard protocol
//!
//! When the kitty flags include disambiguate (1), report event types (2) or
//! report all keys (8), keys are encoded as the kitty keyboard protocol
//! specifies, with every combination of the five flags, matching kitty's
//! own encoder and the test vectors of its spec:
//!
//! - Text producing keys send their text, unless all keys are reported.
//!   With report associated text (16, only meaningful with 8) the text is
//!   embedded, cut short at a code point so a sequence stays within 128
//!   bytes.
//! - Enter, Tab and Backspace without modifiers (lock states aside) keep
//!   their legacy bytes and have no release events unless all keys are
//!   reported.
//! - Keypad keys get their own key numbers with disambiguate or report all
//!   keys, and act as the main keyboard keys otherwise.
//! - Modifier and lock keys are only reported with report all keys.
//! - Caps Lock and Num Lock are included in the modifiers, as the protocol
//!   requires; `modify_other_keys`, `app_cursor` and `app_keypad` are
//!   ignored.
//! - Report alternate keys (4) adds the shifted key (when Shift is held) and
//!   the `base_layout` key to `CSI u` sequences.
//! - With report event types alone, presses of modified character keys use
//!   the spec's legacy algorithm (`ctrl+a` sends `^A`; combinations it does
//!   not cover, like `ctrl+shift+a`, use `CSI u`), and Escape presses send
//!   ESC. Kitty also sends ESC for Escape releases; meltty sends
//!   `CSI 27;1:3u` so that a release is never mistaken for a press.
//!
//! Flags 4 and 16 without 1, 2 or 8 do not change the encoding, so the
//! legacy rules apply.
//!
//! [`KeyLocation::Numpad`]: crate::KeyLocation::Numpad
//! [`Key::Char`]: crate::Key::Char
//! [`Key::Named`]: crate::Key::Named
//! [`NamedKey::Enter`]: crate::NamedKey::Enter

mod kitty;
mod legacy;

use crate::key::{Key, KeyEvent, KeyLocation, NamedKey};
use crate::modes::{KeyboardModes, KittyKeyboardFlags};
use crate::write::{is_control, utf8};

/// Append the bytes for `event` to `out`.
///
/// Returns whether anything was appended. Release events produce nothing
/// unless the kitty `REPORT_EVENT_TYPES` flag is set.
pub fn encode_key(event: &KeyEvent, modes: &KeyboardModes, out: &mut Vec<u8>) -> bool {
    let start = out.len();
    if let Some(kind) = Kind::of(event) {
        if kitty::active(modes.kitty) {
            kitty::encode(event, kind, modes, out);
        } else {
            legacy::encode(event, kind, modes, out);
        }
    }
    out.len() > start
}

/// Append committed text that has no key event of its own (IME commits,
/// dictation, the character viewer) to `out`.
///
/// The text is sent as UTF-8, except with the kitty flags report all keys
/// and report associated text, where it is sent as text-only events
/// (`CSI 0 ; ; code:code… u`, split so each sequence stays within 128
/// bytes). Control characters are dropped: committed text never contains
/// them, and dropping them keeps a misbehaving input method from injecting
/// escape sequences. Returns whether anything was appended.
pub fn encode_text(text: &str, modes: &KeyboardModes, out: &mut Vec<u8>) -> bool {
    let start = out.len();
    let embed = KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
        | KittyKeyboardFlags::REPORT_ASSOCIATED_TEXT;
    if modes.kitty.contains(embed) {
        kitty::text_event(text, out);
    } else {
        for c in text.chars().filter(|&c| !is_control(c)) {
            utf8(out, c);
        }
    }
    out.len() > start
}

/// What a key is, for encoding purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A key that produces a character; the unshifted (lowercase) one.
    Text(char),
    /// A functional key.
    Func(Func),
}

/// Functional keys, including the keypad copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Func {
    Escape,
    Enter,
    Tab,
    Backspace,
    Insert,
    Delete,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    /// Keypad 5 with Num Lock off.
    Begin,
    CapsLock,
    ScrollLock,
    NumLock,
    PrintScreen,
    Pause,
    Menu,
    /// F1..=F35.
    F(u8),
    Kp(Kp),
    MediaPlay,
    MediaPause,
    MediaPlayPause,
    MediaStop,
    MediaTrackNext,
    MediaTrackPrevious,
    VolumeDown,
    VolumeUp,
    VolumeMute,
    /// A modifier key itself.
    Modifier(ModKey),
}

/// Keypad keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kp {
    /// 0..=9.
    Digit(u8),
    Decimal,
    Separator,
    Divide,
    Multiply,
    Subtract,
    Add,
    Equal,
    Enter,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    Delete,
}

/// Modifier keys, by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModKey {
    Shift { right: bool },
    Control { right: bool },
    Alt { right: bool },
    Super { right: bool },
    Hyper { right: bool },
    Meta { right: bool },
    IsoLevel3Shift,
    IsoLevel5Shift,
}

impl Kind {
    /// Classify an event. `None` for keys that can never be encoded
    /// (invalid function key numbers, stray control characters).
    pub(crate) fn of(ev: &KeyEvent) -> Option<Kind> {
        let numpad = ev.location == KeyLocation::Numpad;
        let right = ev.location == KeyLocation::Right;
        let kind = match ev.key {
            Key::Char(c) => match c {
                // Be lenient with callers that report these keys as text.
                '\r' | '\n' => Kind::Func(Func::Enter),
                '\t' => Kind::Func(Func::Tab),
                '\x1b' => Kind::Func(Func::Escape),
                '\x08' | '\x7f' => Kind::Func(Func::Backspace),
                c if is_control(c) => return None,
                c if numpad => match c {
                    '0'..='9' => Kind::Func(Func::Kp(Kp::Digit(c as u8 - b'0'))),
                    '.' => Kind::Func(Func::Kp(Kp::Decimal)),
                    ',' => Kind::Func(Func::Kp(Kp::Separator)),
                    '/' => Kind::Func(Func::Kp(Kp::Divide)),
                    '*' => Kind::Func(Func::Kp(Kp::Multiply)),
                    '-' => Kind::Func(Func::Kp(Kp::Subtract)),
                    '+' => Kind::Func(Func::Kp(Kp::Add)),
                    '=' => Kind::Func(Func::Kp(Kp::Equal)),
                    c => Kind::Text(lowercase(c)),
                },
                c => Kind::Text(lowercase(c)),
            },
            Key::Named(named) => Kind::Func(match named {
                NamedKey::Escape => Func::Escape,
                NamedKey::Enter if numpad => Func::Kp(Kp::Enter),
                NamedKey::Enter => Func::Enter,
                NamedKey::Tab => Func::Tab,
                NamedKey::Backspace => Func::Backspace,
                NamedKey::Insert if numpad => Func::Kp(Kp::Insert),
                NamedKey::Insert => Func::Insert,
                NamedKey::Delete if numpad => Func::Kp(Kp::Delete),
                NamedKey::Delete => Func::Delete,
                NamedKey::ArrowLeft if numpad => Func::Kp(Kp::Left),
                NamedKey::ArrowLeft => Func::Left,
                NamedKey::ArrowRight if numpad => Func::Kp(Kp::Right),
                NamedKey::ArrowRight => Func::Right,
                NamedKey::ArrowUp if numpad => Func::Kp(Kp::Up),
                NamedKey::ArrowUp => Func::Up,
                NamedKey::ArrowDown if numpad => Func::Kp(Kp::Down),
                NamedKey::ArrowDown => Func::Down,
                NamedKey::PageUp if numpad => Func::Kp(Kp::PageUp),
                NamedKey::PageUp => Func::PageUp,
                NamedKey::PageDown if numpad => Func::Kp(Kp::PageDown),
                NamedKey::PageDown => Func::PageDown,
                NamedKey::Home if numpad => Func::Kp(Kp::Home),
                NamedKey::Home => Func::Home,
                NamedKey::End if numpad => Func::Kp(Kp::End),
                NamedKey::End => Func::End,
                NamedKey::Begin => Func::Begin,
                NamedKey::CapsLock => Func::CapsLock,
                NamedKey::ScrollLock => Func::ScrollLock,
                NamedKey::NumLock => Func::NumLock,
                NamedKey::PrintScreen => Func::PrintScreen,
                NamedKey::Pause => Func::Pause,
                NamedKey::ContextMenu => Func::Menu,
                NamedKey::F(n @ 1..=35) => Func::F(n),
                NamedKey::F(_) => return None,
                NamedKey::Shift => Func::Modifier(ModKey::Shift { right }),
                NamedKey::Control => Func::Modifier(ModKey::Control { right }),
                NamedKey::Alt => Func::Modifier(ModKey::Alt { right }),
                NamedKey::Super => Func::Modifier(ModKey::Super { right }),
                NamedKey::Hyper => Func::Modifier(ModKey::Hyper { right }),
                NamedKey::Meta => Func::Modifier(ModKey::Meta { right }),
                NamedKey::IsoLevel3Shift => Func::Modifier(ModKey::IsoLevel3Shift),
                NamedKey::IsoLevel5Shift => Func::Modifier(ModKey::IsoLevel5Shift),
                NamedKey::MediaPlay => Func::MediaPlay,
                NamedKey::MediaPause => Func::MediaPause,
                NamedKey::MediaPlayPause => Func::MediaPlayPause,
                NamedKey::MediaStop => Func::MediaStop,
                NamedKey::MediaTrackNext => Func::MediaTrackNext,
                NamedKey::MediaTrackPrevious => Func::MediaTrackPrevious,
                NamedKey::AudioVolumeDown => Func::VolumeDown,
                NamedKey::AudioVolumeUp => Func::VolumeUp,
                NamedKey::AudioVolumeMute => Func::VolumeMute,
            }),
        };
        Some(kind)
    }
}

impl Kp {
    /// The character a keypad digit or operator types.
    pub(crate) fn char(self) -> Option<char> {
        Some(match self {
            Kp::Digit(d) => char::from(b'0' + d),
            Kp::Decimal => '.',
            Kp::Separator => ',',
            Kp::Divide => '/',
            Kp::Multiply => '*',
            Kp::Subtract => '-',
            Kp::Add => '+',
            Kp::Equal => '=',
            _ => return None,
        })
    }
}

/// The event's text, if it is non-empty and free of control characters.
pub(crate) fn printable_text(ev: &KeyEvent) -> Option<&str> {
    ev.text
        .as_deref()
        .filter(|t| !t.is_empty() && !t.chars().any(is_control))
}

/// The character the key produces: shifted if Shift is held.
pub(crate) fn produced_char(ev: &KeyEvent, key: char, shift: bool) -> char {
    if shift {
        ev.shifted.unwrap_or_else(|| uppercase(key))
    } else {
        key
    }
}

/// `c` lowercased, if that is a single character.
pub(crate) fn lowercase(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// `c` uppercased, if that is a single character.
pub(crate) fn uppercase(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// The character a key of the US PC-101 layout produces with Shift.
pub(crate) fn us_shifted(c: char) -> char {
    match c {
        'a'..='z' => c.to_ascii_uppercase(),
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '`' => '~',
        c => c,
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    //! Builders for key events in tests.

    use crate::key::{Key, KeyEvent, KeyLocation, KeyState, Modifiers, NamedKey};
    use crate::keyboard::us_shifted;
    use crate::modes::{KeyboardModes, KittyKeyboardFlags};

    /// A key event builder.
    #[derive(Debug, Clone)]
    pub(crate) struct K(pub(crate) KeyEvent);

    impl K {
        /// A character key on the US layout, with text as the OS would
        /// report it for the modifiers given later.
        pub(crate) fn ch(c: char) -> K {
            let shifted = us_shifted(c);
            K(KeyEvent {
                key: Key::Char(c),
                shifted: (shifted != c).then_some(shifted),
                text: Some(c.to_string()),
                ..Default::default()
            })
        }

        /// A character key with no text at all.
        pub(crate) fn bare(c: char) -> K {
            K(KeyEvent {
                key: Key::Char(c),
                ..Default::default()
            })
        }

        /// A named key (no text).
        pub(crate) fn named(n: NamedKey) -> K {
            K(KeyEvent {
                key: Key::Named(n),
                ..Default::default()
            })
        }

        /// Hold modifiers. With Shift, the text becomes the shifted text.
        pub(crate) fn mods(mut self, mods: Modifiers) -> K {
            self.0.mods = mods;
            if let (Key::Char(c), true) = (self.0.key, mods.contains(Modifiers::SHIFT))
                && self.0.text.is_some()
            {
                let shifted = self.0.shifted.unwrap_or(c);
                self.0.text = Some(shifted.to_string());
            }
            self
        }

        pub(crate) fn text(mut self, text: Option<&str>) -> K {
            self.0.text = text.map(str::to_owned);
            self
        }

        pub(crate) fn shifted(mut self, c: Option<char>) -> K {
            self.0.shifted = c;
            self
        }

        pub(crate) fn base(mut self, c: char) -> K {
            self.0.base_layout = Some(c);
            self
        }

        pub(crate) fn at(mut self, location: KeyLocation) -> K {
            self.0.location = location;
            self
        }

        pub(crate) fn numpad(self) -> K {
            self.at(KeyLocation::Numpad)
        }

        pub(crate) fn repeat(mut self) -> K {
            self.0.state = KeyState::Repeat;
            self
        }

        pub(crate) fn release(mut self) -> K {
            self.0.state = KeyState::Release;
            self
        }
    }

    /// Encode with the given modes.
    pub(crate) fn enc(k: &K, modes: &KeyboardModes) -> Vec<u8> {
        let mut out = Vec::new();
        let wrote = super::encode_key(&k.0, modes, &mut out);
        assert_eq!(wrote, !out.is_empty());
        out
    }

    /// Default legacy modes.
    pub(crate) fn legacy() -> KeyboardModes {
        KeyboardModes::default()
    }

    /// Modes with the given kitty flags.
    pub(crate) fn kitty(bits: u8) -> KeyboardModes {
        KeyboardModes {
            kitty: KittyKeyboardFlags::from_bits_truncate(bits),
            ..KeyboardModes::default()
        }
    }

    /// Escape bytes for readable assertion failures.
    pub(crate) fn show(bytes: &[u8]) -> String {
        bytes.escape_ascii().to_string()
    }

    /// Assert a table of `(event, expected bytes)` under `modes`.
    #[track_caller]
    pub(crate) fn check(modes: &KeyboardModes, cases: &[(K, &[u8])]) {
        let mut failures = Vec::new();
        for (k, want) in cases {
            let got = enc(k, modes);
            if got != *want {
                failures.push(format!(
                    "{:?}\n    want {}\n     got {}",
                    k.0,
                    show(want),
                    show(&got)
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} cases failed:\n{}",
            failures.len(),
            cases.len(),
            failures.join("\n")
        );
    }

    pub(crate) const S: Modifiers = Modifiers::SHIFT;
    pub(crate) const A: Modifiers = Modifiers::ALT;
    pub(crate) const C: Modifiers = Modifiers::CTRL;
    pub(crate) const SUP: Modifiers = Modifiers::SUPER;
    pub(crate) const CAPS: Modifiers = Modifiers::CAPS_LOCK;
    pub(crate) const NUM: Modifiers = Modifiers::NUM_LOCK;
    pub(crate) const NONE: Modifiers = Modifiers::empty();
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_util::*;

    #[test]
    fn classifies_keypad_keys() {
        assert_eq!(
            Kind::of(&K::ch('7').numpad().0),
            Some(Kind::Func(Func::Kp(Kp::Digit(7))))
        );
        assert_eq!(
            Kind::of(&K::named(NamedKey::Enter).numpad().0),
            Some(Kind::Func(Func::Kp(Kp::Enter)))
        );
        assert_eq!(
            Kind::of(&K::named(NamedKey::Home).numpad().0),
            Some(Kind::Func(Func::Kp(Kp::Home)))
        );
        assert_eq!(Kind::of(&K::ch('7').0), Some(Kind::Text('7')));
    }

    #[test]
    fn classifies_leniently() {
        assert_eq!(Kind::of(&K::bare('\r').0), Some(Kind::Func(Func::Enter)));
        assert_eq!(
            Kind::of(&K::bare('\x7f').0),
            Some(Kind::Func(Func::Backspace))
        );
        assert_eq!(Kind::of(&K::bare('\x01').0), None);
        assert_eq!(Kind::of(&K::bare('A').0), Some(Kind::Text('a')));
        assert_eq!(Kind::of(&K::named(NamedKey::F(0)).0), None);
        assert_eq!(Kind::of(&K::named(NamedKey::F(36)).0), None);
    }

    #[test]
    fn printable_text_rejects_controls() {
        assert_eq!(printable_text(&K::ch('a').0), Some("a"));
        assert_eq!(printable_text(&K::ch('a').text(Some("\u{1}")).0), None);
        assert_eq!(printable_text(&K::ch('a').text(Some("")).0), None);
        assert_eq!(printable_text(&K::ch('a').text(None).0), None);
    }

    #[test]
    fn produced_char_uses_shifted_or_uppercase() {
        let ev = K::ch('1').0;
        assert_eq!(produced_char(&ev, '1', true), '!');
        assert_eq!(produced_char(&ev, '1', false), '1');
        let ev = K::bare('ą').0;
        assert_eq!(produced_char(&ev, 'ą', true), 'Ą');
    }
}
