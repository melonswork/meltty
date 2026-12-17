//! Platform-independent keyboard event model.
//!
//! The binary converts winit events into [`KeyEvent`]; keybinding lookup
//! ([`KeyCombo::matches`]) and the byte encoders work on this model only.

use std::fmt;
use std::str::FromStr;

use bitflags::bitflags;

bitflags! {
    /// Modifier keys.
    ///
    /// Bit values match the kitty keyboard protocol, where the encoded
    /// modifier parameter is `1 + bits`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
    pub struct Modifiers: u8 {
        /// Shift.
        const SHIFT = 1;
        /// Alt, called Option on macOS.
        const ALT = 2;
        /// Control.
        const CTRL = 4;
        /// Super: Command on macOS, the logo key on Linux.
        const SUPER = 8;
        /// Hyper, the kitty keyboard protocol's bit. No keyboard reports
        /// it to meltty, so a key combo cannot name it.
        const HYPER = 16;
        /// Meta, the kitty keyboard protocol's bit. No keyboard reports
        /// it to meltty; a key combo's `meta` is [`Modifiers::SUPER`].
        const META = 32;
        /// Caps Lock is on.
        const CAPS_LOCK = 64;
        /// Num Lock is on.
        const NUM_LOCK = 128;
    }
}

impl Modifiers {
    /// The modifiers that take part in keybinding matching (lock states
    /// are ignored).
    pub const BINDABLE: Modifiers = Modifiers::SHIFT
        .union(Modifiers::ALT)
        .union(Modifiers::CTRL)
        .union(Modifiers::SUPER)
        .union(Modifiers::HYPER)
        .union(Modifiers::META);

    /// These modifiers without the lock-state bits.
    pub fn bindable(self) -> Modifiers {
        self & Self::BINDABLE
    }
}

/// Keys that do not produce a printable character on their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NamedKey {
    /// Escape.
    Escape,
    /// Enter / Return.
    Enter,
    /// Tab.
    Tab,
    /// Backspace (macOS "delete").
    Backspace,
    /// Insert.
    Insert,
    /// Forward delete (macOS fn+delete).
    Delete,
    /// Left arrow.
    ArrowLeft,
    /// Right arrow.
    ArrowRight,
    /// Up arrow.
    ArrowUp,
    /// Down arrow.
    ArrowDown,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// Home.
    Home,
    /// End.
    End,
    /// Keypad 5 with Num Lock off ("Begin"/"Clear").
    Begin,
    /// Caps Lock key itself.
    CapsLock,
    /// Scroll Lock.
    ScrollLock,
    /// Num Lock key itself.
    NumLock,
    /// Print Screen.
    PrintScreen,
    /// Pause / Break.
    Pause,
    /// Context menu key.
    ContextMenu,
    /// Function key F1..=F35. Values outside that range are invalid.
    F(u8),
    /// Shift key itself (side in [`KeyEvent::location`]).
    Shift,
    /// Control key itself.
    Control,
    /// Alt/Option key itself.
    Alt,
    /// Super/Command key itself.
    Super,
    /// Hyper key itself.
    Hyper,
    /// Meta key itself.
    Meta,
    /// ISO Level 3 shift (AltGr).
    IsoLevel3Shift,
    /// ISO Level 5 shift.
    IsoLevel5Shift,
    /// Media: play.
    MediaPlay,
    /// Media: pause.
    MediaPause,
    /// Media: play/pause toggle.
    MediaPlayPause,
    /// Media: stop.
    MediaStop,
    /// Media: next track.
    MediaTrackNext,
    /// Media: previous track.
    MediaTrackPrevious,
    /// Volume down.
    AudioVolumeDown,
    /// Volume up.
    AudioVolumeUp,
    /// Mute.
    AudioVolumeMute,
}

/// A logical key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    /// A key that produces a character. For letters this is always the
    /// lowercase, unshifted character; space is `Char(' ')`.
    Char(char),
    /// A non-character key.
    Named(NamedKey),
}

/// Which physical copy of a key was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum KeyLocation {
    /// The only or main copy.
    #[default]
    Standard,
    /// Left-hand copy (modifiers).
    Left,
    /// Right-hand copy (modifiers).
    Right,
    /// The numeric keypad.
    Numpad,
}

/// Press, auto-repeat or release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum KeyState {
    /// Key went down.
    #[default]
    Press,
    /// Key is held and auto-repeating.
    Repeat,
    /// Key went up.
    Release,
}

/// A keyboard event, independent of the windowing library.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyEvent {
    /// The key in the current layout with no modifiers applied
    /// (`'a'` for shift+a, `'1'` for shift+1 on a US layout).
    pub key: Key,
    /// The character the key produces with Shift applied, if any
    /// (`'A'`, `'!'`). Used for kitty's alternate keys and for matching
    /// bindings such as `cmd+plus`.
    pub shifted: Option<char>,
    /// The key at this physical position in the US PC-101 layout, when it
    /// differs from `key` (kitty's "base layout key"; lets `ctrl+c` work on
    /// a Cyrillic layout).
    pub base_layout: Option<char>,
    /// Text the key inserts with all modifiers applied (including composed
    /// and dead-key text), if any.
    pub text: Option<String>,
    /// Modifiers held, including lock states.
    pub mods: Modifiers,
    /// Physical location of the key.
    pub location: KeyLocation,
    /// Press, repeat or release.
    pub state: KeyState,
}

impl KeyEvent {
    /// The US-layout key that keybindings may match instead of the key
    /// itself: only for keys that type a non-ASCII character (`ctrl+с` on
    /// a Cyrillic layout matches `ctrl+c`, `cmd+é` on AZERTY `cmd+2`) and
    /// for the number row (AZERTY's `&` matches `cmd+1`). Other ASCII keys
    /// stand for themselves: AZERTY's A key, at US Q, does not match
    /// `cmd+q`.
    pub fn binding_base_layout(&self) -> Option<char> {
        let base = self.base_layout?;
        match self.key {
            Key::Char(c) if c.is_ascii() && !base.is_ascii_digit() => None,
            _ => Some(base),
        }
    }
}

impl Default for Key {
    fn default() -> Self {
        Key::Named(NamedKey::Escape)
    }
}

/// A key plus modifiers, as written in keybindings (`"cmd+shift+d"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyCombo {
    /// The key. Letters are lowercase.
    pub key: Key,
    /// Required modifiers, lock states excluded.
    pub mods: Modifiers,
}

impl KeyCombo {
    /// Create a combo; letters are lowercased and lock bits dropped.
    pub fn new(key: Key, mods: Modifiers) -> Self {
        let key = match key {
            Key::Char(c) => Key::Char(lowercase(c)),
            named => named,
        };
        KeyCombo {
            key,
            mods: mods.bindable(),
        }
    }

    /// Whether a key event triggers this combo.
    ///
    /// Matches, in order: the unshifted key with exactly these modifiers;
    /// the shifted character with Shift consumed (so `cmd+plus` matches
    /// cmd+shift+= on a US layout); and the US-layout key at the same
    /// physical position (so bindings work on non-Latin layouts; see
    /// [`KeyEvent::binding_base_layout`]).
    /// Release events never match.
    pub fn matches(&self, ev: &KeyEvent) -> bool {
        if ev.state == KeyState::Release {
            return false;
        }
        let mods = ev.mods.bindable();
        let ev_key = match ev.key {
            Key::Char(c) => Key::Char(lowercase(c)),
            named => named,
        };
        if ev_key == self.key && mods == self.mods {
            return true;
        }
        if let (Key::Char(want), Some(shifted)) = (self.key, ev.shifted)
            && mods.contains(Modifiers::SHIFT)
            && mods - Modifiers::SHIFT == self.mods
            && shifted == want
            && Key::Char(lowercase(shifted)) != ev_key
        {
            return true;
        }
        if let (Key::Char(want), Some(base)) = (self.key, ev.binding_base_layout())
            && mods == self.mods
            && lowercase(base) == want
        {
            return true;
        }
        false
    }
}

fn lowercase(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// Error from parsing a [`KeyCombo`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyComboError {
    /// The string was empty or had an empty segment.
    #[error("empty key combo")]
    Empty,
    /// A segment is not a known key name.
    #[error("unknown key `{0}`")]
    UnknownKey(String),
    /// A modifier appears twice or a key appears before a modifier.
    #[error("invalid key combo `{0}`")]
    Invalid(String),
    /// A modifier no keyboard reports to meltty (`hyper`): a binding
    /// with it could never fire.
    #[error("unsupported modifier `{0}`")]
    UnsupportedModifier(String),
}

const MODIFIER_NAMES: &[(&str, Modifiers)] = &[
    ("ctrl", Modifiers::CTRL),
    ("control", Modifiers::CTRL),
    ("shift", Modifiers::SHIFT),
    ("alt", Modifiers::ALT),
    ("opt", Modifiers::ALT),
    ("option", Modifiers::ALT),
    ("cmd", Modifiers::SUPER),
    ("command", Modifiers::SUPER),
    ("super", Modifiers::SUPER),
    ("win", Modifiers::SUPER),
    ("logo", Modifiers::SUPER),
    // KDE calls the logo key Meta.
    ("meta", Modifiers::SUPER),
];

/// Modifiers that are spelled right but never reach meltty: winit
/// reports Shift, Ctrl, Alt and Super only.
const UNSUPPORTED_MODIFIERS: &[&str] = &["hyper"];

const NAMED_KEYS: &[(&str, NamedKey)] = &[
    ("escape", NamedKey::Escape),
    ("esc", NamedKey::Escape),
    ("enter", NamedKey::Enter),
    ("return", NamedKey::Enter),
    ("tab", NamedKey::Tab),
    ("backspace", NamedKey::Backspace),
    ("insert", NamedKey::Insert),
    ("delete", NamedKey::Delete),
    ("del", NamedKey::Delete),
    ("left", NamedKey::ArrowLeft),
    ("right", NamedKey::ArrowRight),
    ("up", NamedKey::ArrowUp),
    ("down", NamedKey::ArrowDown),
    ("pageup", NamedKey::PageUp),
    ("page_up", NamedKey::PageUp),
    ("pgup", NamedKey::PageUp),
    ("pagedown", NamedKey::PageDown),
    ("page_down", NamedKey::PageDown),
    ("pgdn", NamedKey::PageDown),
    ("home", NamedKey::Home),
    ("end", NamedKey::End),
    ("begin", NamedKey::Begin),
    ("capslock", NamedKey::CapsLock),
    ("scrolllock", NamedKey::ScrollLock),
    ("numlock", NamedKey::NumLock),
    ("printscreen", NamedKey::PrintScreen),
    ("pause", NamedKey::Pause),
    ("menu", NamedKey::ContextMenu),
];

const CHAR_NAMES: &[(&str, char)] = &[
    ("space", ' '),
    ("plus", '+'),
    ("minus", '-'),
    ("equal", '='),
    ("equals", '='),
    ("comma", ','),
    ("period", '.'),
    ("dot", '.'),
    ("slash", '/'),
    ("backslash", '\\'),
    ("semicolon", ';'),
    ("colon", ':'),
    ("quote", '\''),
    ("apostrophe", '\''),
    ("doublequote", '"'),
    ("grave", '`'),
    ("backtick", '`'),
    ("tilde", '~'),
    ("bracketleft", '['),
    ("bracketright", ']'),
    ("braceleft", '{'),
    ("braceright", '}'),
    ("underscore", '_'),
];

fn parse_key(name: &str) -> Option<Key> {
    let lower = name.to_ascii_lowercase();
    if let Some(&(_, k)) = NAMED_KEYS.iter().find(|(n, _)| *n == lower) {
        return Some(Key::Named(k));
    }
    if let Some(&(_, c)) = CHAR_NAMES.iter().find(|(n, _)| *n == lower) {
        return Some(Key::Char(c));
    }
    if let Some(num) = lower.strip_prefix('f')
        && let Ok(n) = num.parse::<u8>()
        && (1..=35).contains(&n)
    {
        return Some(Key::Named(NamedKey::F(n)));
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(Key::Char(lowercase(c))),
        _ => None,
    }
}

impl FromStr for KeyCombo {
    type Err = KeyComboError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.is_empty() {
            return Err(KeyComboError::Empty);
        }
        // "cmd++" means cmd and the '+' key.
        let (body, trailing_plus) = match s.strip_suffix("++") {
            Some(rest) => (rest, true),
            None if s == "+" => ("", true),
            None => (s, false),
        };
        let mut segments: Vec<&str> = if body.is_empty() {
            Vec::new()
        } else {
            body.split('+').map(str::trim).collect()
        };
        if segments.iter().any(|seg| seg.is_empty()) {
            return Err(KeyComboError::Empty);
        }
        let key_name = if trailing_plus {
            "+"
        } else {
            segments.pop().ok_or(KeyComboError::Empty)?
        };
        let mut mods = Modifiers::empty();
        for seg in segments {
            let lower = seg.to_ascii_lowercase();
            let Some(&(_, m)) = MODIFIER_NAMES.iter().find(|(n, _)| *n == lower) else {
                if UNSUPPORTED_MODIFIERS.contains(&lower.as_str()) {
                    return Err(KeyComboError::UnsupportedModifier(lower));
                }
                return Err(KeyComboError::Invalid(s.to_owned()));
            };
            if mods.contains(m) {
                return Err(KeyComboError::Invalid(s.to_owned()));
            }
            mods |= m;
        }
        let key =
            parse_key(key_name).ok_or_else(|| KeyComboError::UnknownKey(key_name.to_owned()))?;
        Ok(KeyCombo::new(key, mods))
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let order = [
            (Modifiers::CTRL, "ctrl"),
            (Modifiers::ALT, "alt"),
            (Modifiers::SHIFT, "shift"),
            (
                Modifiers::SUPER,
                if cfg!(target_os = "macos") {
                    "cmd"
                } else {
                    "super"
                },
            ),
            (Modifiers::HYPER, "hyper"),
            (Modifiers::META, "meta"),
        ];
        for (m, name) in order {
            if self.mods.contains(m) {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            Key::Char(c) => match CHAR_NAMES.iter().find(|(_, ch)| *ch == c) {
                Some((name, _)) => f.write_str(name),
                None => write!(f, "{c}"),
            },
            Key::Named(NamedKey::F(n)) => write!(f, "f{n}"),
            Key::Named(named) => match NAMED_KEYS.iter().find(|(_, k)| *k == named) {
                Some((name, _)) => f.write_str(name),
                None => write!(f, "{named:?}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(s: &str) -> KeyCombo {
        s.parse().unwrap()
    }

    fn press(key: Key, mods: Modifiers) -> KeyEvent {
        KeyEvent {
            key,
            mods,
            ..Default::default()
        }
    }

    #[test]
    fn parses_modifiers_and_letters_case_insensitively() {
        let c = combo("Ctrl+Shift+O");
        assert_eq!(c.key, Key::Char('o'));
        assert_eq!(c.mods, Modifiers::CTRL | Modifiers::SHIFT);
        assert_eq!(combo("cmd+d").mods, Modifiers::SUPER);
        assert_eq!(combo("command+d"), combo("super+d"));
        assert_eq!(combo("opt+left"), combo("alt+left"));
    }

    #[test]
    fn parses_named_and_function_keys() {
        assert_eq!(combo("alt+left").key, Key::Named(NamedKey::ArrowLeft));
        assert_eq!(combo("ctrl+pagedown").key, Key::Named(NamedKey::PageDown));
        assert_eq!(combo("f11").key, Key::Named(NamedKey::F(11)));
        assert_eq!(combo("cmd+shift+enter").key, Key::Named(NamedKey::Enter));
        assert_eq!(combo("cmd+[").key, Key::Char('['));
        assert!("f36".parse::<KeyCombo>().is_err());
    }

    #[test]
    fn parses_plus_key() {
        assert_eq!(combo("cmd+plus").key, Key::Char('+'));
        assert_eq!(combo("cmd++"), combo("cmd+plus"));
        assert_eq!(combo("+").key, Key::Char('+'));
        assert_eq!(combo("+").mods, Modifiers::empty());
    }

    #[test]
    fn rejects_bad_combos() {
        assert_eq!("".parse::<KeyCombo>(), Err(KeyComboError::Empty));
        assert!("ctrl+".parse::<KeyCombo>().is_err());
        assert!("ctrl+ctrl+a".parse::<KeyCombo>().is_err());
        assert!("a+ctrl".parse::<KeyCombo>().is_err());
        assert!(matches!(
            "ctrl+nope".parse::<KeyCombo>(),
            Err(KeyComboError::UnknownKey(_))
        ));
    }

    #[test]
    fn meta_is_super() {
        assert_eq!(combo("meta+p"), combo("super+p"));
        assert_eq!(combo("META+shift+p"), combo("cmd+shift+p"));
        assert!("meta+cmd+p".parse::<KeyCombo>().is_err());
    }

    #[test]
    fn hyper_is_refused() {
        assert_eq!(
            "hyper+a".parse::<KeyCombo>(),
            Err(KeyComboError::UnsupportedModifier("hyper".into()))
        );
    }

    #[test]
    fn display_round_trips() {
        for s in [
            "ctrl+shift+o",
            "alt+left",
            "f11",
            "ctrl+plus",
            "ctrl+space",
            "ctrl+[",
        ] {
            let c = combo(s);
            assert_eq!(combo(&c.to_string()), c, "{s}");
        }
    }

    #[test]
    fn matches_exact_and_ignores_lock_states() {
        let c = combo("ctrl+shift+o");
        let mut ev = press(Key::Char('o'), Modifiers::CTRL | Modifiers::SHIFT);
        ev.shifted = Some('O');
        assert!(c.matches(&ev));
        ev.mods |= Modifiers::CAPS_LOCK | Modifiers::NUM_LOCK;
        assert!(c.matches(&ev));
        ev.mods = Modifiers::CTRL;
        assert!(!c.matches(&ev));
    }

    #[test]
    fn matches_shifted_character_with_shift_consumed() {
        // cmd+shift+= on a US layout produces '+'.
        let mut ev = press(Key::Char('='), Modifiers::SUPER | Modifiers::SHIFT);
        ev.shifted = Some('+');
        assert!(combo("cmd+plus").matches(&ev));
        assert!(combo("cmd+shift+equal").matches(&ev));
        assert!(!combo("cmd+equal").matches(&ev));
    }

    #[test]
    fn shift_letter_does_not_match_unshifted_binding() {
        let mut ev = press(Key::Char('d'), Modifiers::SUPER | Modifiers::SHIFT);
        ev.shifted = Some('D');
        assert!(combo("cmd+shift+d").matches(&ev));
        assert!(!combo("cmd+d").matches(&ev));
    }

    #[test]
    fn matches_base_layout_key() {
        // ctrl+shift+c pressed on a Cyrillic layout.
        let mut ev = press(Key::Char('с'), Modifiers::CTRL | Modifiers::SHIFT);
        ev.base_layout = Some('c');
        assert!(combo("ctrl+shift+c").matches(&ev));
    }

    #[test]
    fn ascii_keys_do_not_match_their_base_layout_key() {
        // The A key of AZERTY is at the US Q.
        let mut ev = press(Key::Char('a'), Modifiers::SUPER);
        ev.base_layout = Some('q');
        assert!(!combo("cmd+q").matches(&ev));
        assert!(combo("cmd+a").matches(&ev));
        // Dvorak's ' key, also at the US Q.
        ev.key = Key::Char('\'');
        assert!(!combo("cmd+q").matches(&ev));
        // The number row of AZERTY types & and é without Shift.
        ev.key = Key::Char('&');
        ev.base_layout = Some('1');
        assert!(combo("cmd+1").matches(&ev));
        ev.key = Key::Char('é');
        ev.base_layout = Some('2');
        assert!(combo("cmd+2").matches(&ev));
    }

    #[test]
    fn release_never_matches() {
        let mut ev = press(Key::Named(NamedKey::ArrowLeft), Modifiers::ALT);
        assert!(combo("alt+left").matches(&ev));
        ev.state = KeyState::Release;
        assert!(!combo("alt+left").matches(&ev));
    }
}
