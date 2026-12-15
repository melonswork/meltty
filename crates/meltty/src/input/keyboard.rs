//! winit keyboard events → [`meltty_input::KeyEvent`].
//!
//! The window looks a converted event up in the keybindings first and
//! encodes it for the focused pane otherwise (see `window.rs`). This
//! module only converts, following the contract of
//! [`meltty_input::keyboard`]:
//!
//! - `key` is the key without modifiers, letters lowercase; `shifted` the
//!   character with Shift applied when Shift is held; `base_layout` the
//!   US-layout key at the same position when it differs.
//! - Dead keys are not converted: the input method composes them and the
//!   result arrives as committed text.
//! - On macOS, when the Option key held does not act as Alt
//!   (`macos.option_as_alt`), the Alt bit is cleared for the keys Option
//!   composes characters with (character keys without Ctrl or Command),
//!   so the composed character is sent. With other keys (arrows,
//!   Backspace, Command or Ctrl chords) Option composes nothing and stays
//!   Alt. Keybindings see Option on every key ([`Keystroke`]): `alt+left`
//!   and `cmd+alt+i` match whatever `option_as_alt` says.
//! - For modifier keys, `mods` is the state after the event.
//! - winit reports no lock states: the window adds what the platform
//!   knows of them (`platform::lock_modifiers`), with
//!   [`num_lock_shown`] and [`caps_lock_shown`] on Linux.

use meltty_input::{Key, KeyEvent, KeyLocation, KeyState, Modifiers, NamedKey};
use winit::event::ElementState;
use winit::keyboard::{
    Key as WinitKey, KeyCode, KeyLocation as WinitLocation, ModifiersState, NamedKey as WinitNamed,
    PhysicalKey,
};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

/// A winit key event, reduced to what conversion needs (testable without
/// a window system).
#[derive(Debug, Clone)]
pub struct RawKey<'a> {
    /// The key with modifiers applied as winit reports it.
    pub logical: &'a WinitKey,
    /// The key with no modifiers applied.
    pub unmodified: &'a WinitKey,
    /// The text the key inserts.
    pub text: Option<&'a str>,
    /// The physical key.
    pub physical: PhysicalKey,
    /// Location.
    pub location: WinitLocation,
    /// Pressed or released.
    pub state: ElementState,
    /// An auto-repeat.
    pub repeat: bool,
}

impl<'a> RawKey<'a> {
    /// The parts of a winit event, with `unmodified` storage provided by
    /// the caller.
    pub fn from_winit(event: &'a winit::event::KeyEvent, unmodified: &'a WinitKey) -> RawKey<'a> {
        RawKey {
            logical: &event.logical_key,
            unmodified,
            text: event.text.as_deref(),
            physical: event.physical_key,
            location: event.location,
            state: event.state,
            repeat: event.repeat,
        }
    }
}

/// The key without modifiers of a winit event.
pub fn unmodified_key(event: &winit::event::KeyEvent) -> WinitKey {
    event.key_without_modifiers()
}

/// A key event converted for the two things the window does with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keystroke {
    /// What the program and the overlays get: without Alt when the
    /// Option key held composes the key's character (macOS), so the
    /// composed character is sent.
    pub key: KeyEvent,
    /// What keybindings are matched against: every modifier held, Option
    /// included even when it types characters, so the default
    /// `alt+left` (word back) and `cmd+alt+left` (pane focus) work with
    /// `macos.option_as_alt = "none"` (ADR 0005).
    pub bind: KeyEvent,
}

impl Keystroke {
    /// Convert a key event; `alt_is_alt` as for [`convert`].
    pub fn new(raw: &RawKey<'_>, modifiers: ModifiersState, alt_is_alt: bool) -> Option<Self> {
        let bind = convert(raw, modifiers, true)?;
        let key = if alt_is_alt {
            bind.clone()
        } else {
            convert(raw, modifiers, false)?
        };
        Some(Keystroke { key, bind })
    }

    /// A key whose modifiers count the same for both (simulated keys).
    pub fn same(key: KeyEvent) -> Self {
        Keystroke {
            bind: key.clone(),
            key,
        }
    }
}

/// Convert a key event. `alt_is_alt` says whether a held Alt/Option acts
/// as Alt (see `platform::alt_is_alt`); when it does not, Alt is only
/// cleared for keys Option composes characters with. `None` for dead keys
/// and keys winit cannot identify.
pub fn convert(raw: &RawKey<'_>, modifiers: ModifiersState, alt_is_alt: bool) -> Option<KeyEvent> {
    let mut mods = convert_modifiers(modifiers);
    let location = match raw.location {
        WinitLocation::Standard => KeyLocation::Standard,
        WinitLocation::Left => KeyLocation::Left,
        WinitLocation::Right => KeyLocation::Right,
        WinitLocation::Numpad => KeyLocation::Numpad,
    };
    let state = match (raw.state, raw.repeat) {
        (ElementState::Released, _) => KeyState::Release,
        (ElementState::Pressed, true) => KeyState::Repeat,
        (ElementState::Pressed, false) => KeyState::Press,
    };
    let base = base_layout(raw.physical);
    let key = match raw.logical {
        WinitKey::Named(named) => named_key(*named)?,
        WinitKey::Character(_) => match raw.unmodified {
            WinitKey::Character(s) => Key::Char(single_char(s).or(base)?.to_lowercase().next()?),
            WinitKey::Named(named) => named_key(*named)?,
            _ => Key::Char(base?),
        },
        WinitKey::Dead(_) => return None,
        WinitKey::Unidentified(_) => Key::Char(base?),
    };
    if !alt_is_alt && option_composes(key, mods) {
        mods.remove(Modifiers::ALT);
    }
    // A modifier key's own bit reflects the state after the event.
    if let Key::Named(named) = key
        && let Some(bit) = modifier_bit(named)
    {
        mods.set(bit, state != KeyState::Release);
    }
    let shifted = match raw.logical {
        WinitKey::Character(s) if mods.contains(Modifiers::SHIFT) => single_char(s).map(|c| {
            if c.is_lowercase() {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c
            }
        }),
        _ => None,
    };
    let base_layout = match (key, base) {
        (Key::Char(c), Some(b)) if b != c => Some(b),
        _ => None,
    };
    let text = raw
        .text
        .filter(|t| !t.is_empty() && state != KeyState::Release)
        .map(str::to_owned);
    Some(KeyEvent {
        key,
        shifted,
        base_layout,
        text,
        mods,
        location,
        state,
    })
}

/// winit modifiers → meltty modifiers (lock states are not available).
pub fn convert_modifiers(state: ModifiersState) -> Modifiers {
    let mut mods = Modifiers::empty();
    mods.set(Modifiers::SHIFT, state.shift_key());
    mods.set(Modifiers::CTRL, state.control_key());
    mods.set(Modifiers::ALT, state.alt_key());
    mods.set(Modifiers::SUPER, state.super_key());
    mods
}

/// Whether an Option key that does not act as Alt composes the character
/// of `key`: macOS composes with character keys (space included), but not
/// with named keys or while Ctrl or Command is held. Elsewhere Option is
/// Alt, so `alt+left` and `cmd+alt+i` keep working with Option typing
/// characters.
fn option_composes(key: Key, mods: Modifiers) -> bool {
    matches!(key, Key::Char(_)) && !mods.intersects(Modifiers::CTRL | Modifiers::SUPER)
}

/// Whether a key event shows that Num Lock is on: a keypad key that types
/// a character. On Linux the keypad digits are navigation keys (End,
/// Down …) with Num Lock off; macOS keypads always type and have no Num
/// Lock.
pub fn num_lock_shown(raw: &RawKey<'_>) -> bool {
    raw.location == WinitLocation::Numpad && matches!(raw.logical, WinitKey::Character(_))
}

/// Whether a key event shows that Caps Lock is on: a letter in the case
/// Shift does not give, upper case without Shift or lower case with it
/// (Shift undoes Caps Lock on Linux). Other keys do not show it.
pub fn caps_lock_shown(raw: &RawKey<'_>, modifiers: ModifiersState) -> bool {
    let (WinitKey::Character(logical), WinitKey::Character(unmodified)) =
        (raw.logical, raw.unmodified)
    else {
        return false;
    };
    let (Some(c), Some(lower)) = (single_char(logical), single_char(unmodified)) else {
        return false;
    };
    // The letter of the key itself, not one AltGr typed.
    if !lower.is_lowercase() || c.to_lowercase().ne(lower.to_lowercase()) {
        return false;
    }
    if modifiers.shift_key() {
        c.is_lowercase()
    } else {
        c.is_uppercase()
    }
}

/// Whether `key` is a modifier key on its own (Shift, Ctrl, Alt, Super …).
pub fn is_modifier(key: &KeyEvent) -> bool {
    matches!(key.key, Key::Named(named) if modifier_bit(named).is_some())
}

fn modifier_bit(key: NamedKey) -> Option<Modifiers> {
    Some(match key {
        NamedKey::Shift => Modifiers::SHIFT,
        NamedKey::Control => Modifiers::CTRL,
        NamedKey::Alt => Modifiers::ALT,
        NamedKey::Super => Modifiers::SUPER,
        NamedKey::Hyper => Modifiers::HYPER,
        NamedKey::Meta => Modifiers::META,
        _ => return None,
    })
}

fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

/// A winit named key as a meltty key.
fn named_key(key: WinitNamed) -> Option<Key> {
    use NamedKey as N;
    use WinitNamed as W;
    let named = match key {
        W::Space => return Some(Key::Char(' ')),
        W::Escape => N::Escape,
        W::Enter => N::Enter,
        W::Tab => N::Tab,
        W::Backspace => N::Backspace,
        W::Insert => N::Insert,
        W::Delete => N::Delete,
        W::ArrowLeft => N::ArrowLeft,
        W::ArrowRight => N::ArrowRight,
        W::ArrowUp => N::ArrowUp,
        W::ArrowDown => N::ArrowDown,
        W::PageUp => N::PageUp,
        W::PageDown => N::PageDown,
        W::Home => N::Home,
        W::End => N::End,
        W::Clear => N::Begin,
        W::CapsLock => N::CapsLock,
        W::ScrollLock => N::ScrollLock,
        W::NumLock => N::NumLock,
        W::PrintScreen => N::PrintScreen,
        W::Pause => N::Pause,
        W::ContextMenu => N::ContextMenu,
        W::Shift => N::Shift,
        W::Control => N::Control,
        W::Alt => N::Alt,
        W::Super => N::Super,
        W::Meta => N::Meta,
        W::Hyper => N::Hyper,
        W::AltGraph => N::IsoLevel3Shift,
        W::MediaPlay => N::MediaPlay,
        W::MediaPause => N::MediaPause,
        W::MediaPlayPause => N::MediaPlayPause,
        W::MediaStop => N::MediaStop,
        W::MediaTrackNext => N::MediaTrackNext,
        W::MediaTrackPrevious => N::MediaTrackPrevious,
        W::AudioVolumeDown => N::AudioVolumeDown,
        W::AudioVolumeUp => N::AudioVolumeUp,
        W::AudioVolumeMute => N::AudioVolumeMute,
        W::F1 => N::F(1),
        W::F2 => N::F(2),
        W::F3 => N::F(3),
        W::F4 => N::F(4),
        W::F5 => N::F(5),
        W::F6 => N::F(6),
        W::F7 => N::F(7),
        W::F8 => N::F(8),
        W::F9 => N::F(9),
        W::F10 => N::F(10),
        W::F11 => N::F(11),
        W::F12 => N::F(12),
        W::F13 => N::F(13),
        W::F14 => N::F(14),
        W::F15 => N::F(15),
        W::F16 => N::F(16),
        W::F17 => N::F(17),
        W::F18 => N::F(18),
        W::F19 => N::F(19),
        W::F20 => N::F(20),
        W::F21 => N::F(21),
        W::F22 => N::F(22),
        W::F23 => N::F(23),
        W::F24 => N::F(24),
        W::F25 => N::F(25),
        W::F26 => N::F(26),
        W::F27 => N::F(27),
        W::F28 => N::F(28),
        W::F29 => N::F(29),
        W::F30 => N::F(30),
        W::F31 => N::F(31),
        W::F32 => N::F(32),
        W::F33 => N::F(33),
        W::F34 => N::F(34),
        W::F35 => N::F(35),
        _ => return None,
    };
    Some(Key::Named(named))
}

/// The character of the key at this position on a US PC-101 keyboard.
fn base_layout(key: PhysicalKey) -> Option<char> {
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    use KeyCode as K;
    Some(match code {
        K::KeyA => 'a',
        K::KeyB => 'b',
        K::KeyC => 'c',
        K::KeyD => 'd',
        K::KeyE => 'e',
        K::KeyF => 'f',
        K::KeyG => 'g',
        K::KeyH => 'h',
        K::KeyI => 'i',
        K::KeyJ => 'j',
        K::KeyK => 'k',
        K::KeyL => 'l',
        K::KeyM => 'm',
        K::KeyN => 'n',
        K::KeyO => 'o',
        K::KeyP => 'p',
        K::KeyQ => 'q',
        K::KeyR => 'r',
        K::KeyS => 's',
        K::KeyT => 't',
        K::KeyU => 'u',
        K::KeyV => 'v',
        K::KeyW => 'w',
        K::KeyX => 'x',
        K::KeyY => 'y',
        K::KeyZ => 'z',
        K::Digit0 | K::Numpad0 => '0',
        K::Digit1 | K::Numpad1 => '1',
        K::Digit2 | K::Numpad2 => '2',
        K::Digit3 | K::Numpad3 => '3',
        K::Digit4 | K::Numpad4 => '4',
        K::Digit5 | K::Numpad5 => '5',
        K::Digit6 | K::Numpad6 => '6',
        K::Digit7 | K::Numpad7 => '7',
        K::Digit8 | K::Numpad8 => '8',
        K::Digit9 | K::Numpad9 => '9',
        K::Minus | K::NumpadSubtract => '-',
        K::Equal | K::NumpadEqual => '=',
        K::BracketLeft => '[',
        K::BracketRight => ']',
        K::Backslash => '\\',
        K::Semicolon => ';',
        K::Quote => '\'',
        K::Backquote => '`',
        K::Comma | K::NumpadComma => ',',
        K::Period | K::NumpadDecimal => '.',
        K::Slash | K::NumpadDivide => '/',
        K::NumpadAdd => '+',
        K::NumpadMultiply => '*',
        K::Space => ' ',
        _ => return None,
    })
}

/// Releases of keys whose press triggered a keybinding: they must not
/// reach the program either (the kitty protocol reports releases).
#[derive(Debug, Default)]
pub struct SwallowedKeys {
    keys: Vec<PhysicalKey>,
}

impl SwallowedKeys {
    /// Remember that the press of `key` was consumed.
    pub fn swallow(&mut self, key: PhysicalKey) {
        if !self.keys.contains(&key) {
            self.keys.push(key);
        }
    }

    /// Whether the release of `key` is to be dropped (forgets it).
    pub fn take(&mut self, key: PhysicalKey) -> bool {
        let len = self.keys.len();
        self.keys.retain(|k| *k != key);
        self.keys.len() != len
    }

    /// Whether repeats of `key` are to be dropped.
    pub fn contains(&self, key: PhysicalKey) -> bool {
        self.keys.contains(&key)
    }

    /// Forget everything (focus lost: releases go elsewhere).
    pub fn clear(&mut self) {
        self.keys.clear();
    }
}

#[cfg(test)]
mod tests {
    use meltty_config::{Action, Keybindings, Platform};
    use winit::keyboard::SmolStr;

    use super::*;

    fn ch(s: &str) -> WinitKey {
        WinitKey::Character(SmolStr::new(s))
    }

    fn press<'a>(logical: &'a WinitKey, unmodified: &'a WinitKey, code: KeyCode) -> RawKey<'a> {
        RawKey {
            logical,
            unmodified,
            text: None,
            physical: PhysicalKey::Code(code),
            location: WinitLocation::Standard,
            state: ElementState::Pressed,
            repeat: false,
        }
    }

    #[test]
    fn letters_are_lowercase_with_shifted_and_text() {
        let (logical, unmodified) = (ch("A"), ch("a"));
        let mut raw = press(&logical, &unmodified, KeyCode::KeyA);
        raw.text = Some("A");
        let ev = convert(&raw, ModifiersState::SHIFT, true).unwrap();
        assert_eq!(ev.key, Key::Char('a'));
        assert_eq!(ev.shifted, Some('A'));
        assert_eq!(ev.base_layout, None);
        assert_eq!(ev.text.as_deref(), Some("A"));
        assert_eq!(ev.mods, Modifiers::SHIFT);
        assert_eq!(ev.state, KeyState::Press);
    }

    #[test]
    fn other_layouts_get_the_us_base_key() {
        let (logical, unmodified) = (ch("с"), ch("с"));
        let raw = press(&logical, &unmodified, KeyCode::KeyC);
        let ev = convert(&raw, ModifiersState::CONTROL, true).unwrap();
        assert_eq!(ev.key, Key::Char('с'));
        assert_eq!(ev.base_layout, Some('c'));
        assert_eq!(ev.mods, Modifiers::CTRL);
    }

    #[test]
    fn option_not_acting_as_alt_is_cleared() {
        let (logical, unmodified) = (ch("π"), ch("p"));
        let mut raw = press(&logical, &unmodified, KeyCode::KeyP);
        raw.text = Some("π");
        let ev = convert(&raw, ModifiersState::ALT, false).unwrap();
        assert_eq!(ev.key, Key::Char('p'));
        assert_eq!(ev.mods, Modifiers::empty());
        assert_eq!(ev.text.as_deref(), Some("π"));
        let ev = convert(&raw, ModifiersState::ALT, true).unwrap();
        assert_eq!(ev.mods, Modifiers::ALT);
    }

    fn named_press(named: WinitNamed, code: KeyCode) -> (WinitKey, KeyCode) {
        (WinitKey::Named(named), code)
    }

    /// The default macOS binding a key with `mods` triggers when Option
    /// does not act as Alt, and the modifiers the program gets.
    fn macos_binding(
        logical: &WinitKey,
        code: KeyCode,
        text: Option<&str>,
        mods: ModifiersState,
    ) -> (Option<Action>, Modifiers) {
        let mut raw = press(logical, logical, code);
        raw.text = text;
        let stroke = Keystroke::new(&raw, mods, false).unwrap();
        let table = Keybindings::defaults(Platform::MacOs);
        let action = table.lookup(&stroke.bind).map(|b| b.action.clone());
        (action, stroke.key.mods)
    }

    #[test]
    fn option_text_navigation_matches_when_option_types_characters() {
        let text = |s: &str| Some(Action::SendText(s.into()));
        for (named, code, want) in [
            (WinitNamed::ArrowLeft, KeyCode::ArrowLeft, text("\u{1b}b")),
            (WinitNamed::ArrowRight, KeyCode::ArrowRight, text("\u{1b}f")),
            (
                WinitNamed::Backspace,
                KeyCode::Backspace,
                text("\u{1b}\u{7f}"),
            ),
            (WinitNamed::Delete, KeyCode::Delete, text("\u{1b}d")),
        ] {
            let (logical, code) = named_press(named, code);
            let (action, sent) = macos_binding(&logical, code, None, ModifiersState::ALT);
            assert_eq!(action, want, "alt+{named:?}");
            // Option composes nothing with named keys: Alt stays.
            assert_eq!(sent, Modifiers::ALT, "alt+{named:?}");
        }
    }

    #[test]
    fn cmd_option_bindings_match_when_option_types_characters() {
        let cmd_alt = ModifiersState::SUPER | ModifiersState::ALT;
        for (named, code, want) in [
            (
                WinitNamed::ArrowLeft,
                KeyCode::ArrowLeft,
                Action::FocusPaneLeft,
            ),
            (
                WinitNamed::ArrowRight,
                KeyCode::ArrowRight,
                Action::FocusPaneRight,
            ),
            (WinitNamed::ArrowUp, KeyCode::ArrowUp, Action::FocusPaneUp),
            (
                WinitNamed::ArrowDown,
                KeyCode::ArrowDown,
                Action::FocusPaneDown,
            ),
        ] {
            let (logical, code) = named_press(named, code);
            let (action, _) = macos_binding(&logical, code, None, cmd_alt);
            assert_eq!(action, Some(want), "cmd+alt+{named:?}");
        }
        // With Command held, winit reports the key without Option's
        // character.
        let i = ch("i");
        let (action, _) = macos_binding(&i, KeyCode::KeyI, Some("i"), cmd_alt);
        assert_eq!(action, Some(Action::ToggleBroadcastInput));
    }

    #[test]
    fn option_still_types_its_character() {
        let (logical, unmodified) = (ch("ƒ"), ch("f"));
        let mut raw = press(&logical, &unmodified, KeyCode::KeyF);
        raw.text = Some("ƒ");
        let stroke = Keystroke::new(&raw, ModifiersState::ALT, false).unwrap();
        assert_eq!(stroke.key.mods, Modifiers::empty());
        assert_eq!(stroke.key.text.as_deref(), Some("ƒ"));
        assert_eq!(stroke.bind.mods, Modifiers::ALT);
        let table = Keybindings::defaults(Platform::MacOs);
        assert_eq!(table.lookup(&stroke.bind), None);
        // Option acting as Alt: one event for both.
        let stroke = Keystroke::new(&raw, ModifiersState::ALT, true).unwrap();
        assert_eq!(stroke.key, stroke.bind);
        assert_eq!(stroke.key.mods, Modifiers::ALT);
    }

    /// The whole chain with the default configuration: `option_as_alt`
    /// is `"none"`, yet Option+Left moves a word.
    #[cfg(target_os = "macos")]
    #[test]
    fn default_config_option_left_moves_a_word() {
        let config = meltty_config::Config::default();
        let held = winit::event::Modifiers::from(ModifiersState::ALT);
        let alt = crate::platform::alt_is_alt(&config, &held);
        assert!(!alt, "Option types characters by default");
        let left = WinitKey::Named(WinitNamed::ArrowLeft);
        let raw = press(&left, &left, KeyCode::ArrowLeft);
        let stroke = Keystroke::new(&raw, held.state(), alt).unwrap();
        let action = config.keybindings.lookup(&stroke.bind).map(|b| &b.action);
        assert_eq!(action, Some(&Action::SendText("\u{1b}b".into())));
    }

    #[test]
    fn option_typing_characters_is_alt_for_named_keys_and_chords() {
        let alt = ModifiersState::ALT;
        // Unbound keys reach the program with Alt.
        let up = WinitKey::Named(WinitNamed::ArrowUp);
        let up = convert(&press(&up, &up, KeyCode::ArrowUp), alt, false).unwrap();
        assert_eq!(up.mods, Modifiers::ALT);
        let ctrl_alt_x = convert(
            &press(&ch("x"), &ch("x"), KeyCode::KeyX),
            alt | ModifiersState::CONTROL,
            false,
        )
        .unwrap();
        assert_eq!(ctrl_alt_x.mods, Modifiers::CTRL | Modifiers::ALT);
        // With Command held macOS reports the key without Option's effect.
        let i = ch("i");
        let mut cmd_alt_i = press(&i, &i, KeyCode::KeyI);
        cmd_alt_i.text = Some("i");
        let cmd_alt_i = convert(&cmd_alt_i, alt | ModifiersState::SUPER, false).unwrap();
        assert_eq!(cmd_alt_i.mods, Modifiers::SUPER | Modifiers::ALT);
        // Option still types characters: no binding, no Alt.
        let (pi, p) = (ch("π"), ch("p"));
        let mut option_p = press(&pi, &p, KeyCode::KeyP);
        option_p.text = Some("π");
        let stroke = Keystroke::new(&option_p, alt, false).unwrap();
        assert_eq!(stroke.key.mods, Modifiers::empty());
        let table = Keybindings::defaults(Platform::MacOs);
        assert_eq!(table.lookup(&stroke.bind), None);
    }

    #[test]
    fn named_keys_space_and_function_keys() {
        let space = WinitKey::Named(WinitNamed::Space);
        let ev = convert(
            &press(&space, &space, KeyCode::Space),
            ModifiersState::CONTROL,
            true,
        )
        .unwrap();
        assert_eq!(ev.key, Key::Char(' '));
        let f5 = WinitKey::Named(WinitNamed::F5);
        let ev = convert(&press(&f5, &f5, KeyCode::F5), ModifiersState::empty(), true).unwrap();
        assert_eq!(ev.key, Key::Named(NamedKey::F(5)));
    }

    #[test]
    fn dead_keys_are_not_converted() {
        let dead = WinitKey::Dead(Some('´'));
        assert!(
            convert(
                &press(&dead, &dead, KeyCode::KeyE),
                ModifiersState::ALT,
                false
            )
            .is_none()
        );
    }

    #[test]
    fn modifier_keys_report_the_state_after_the_event() {
        let shift = WinitKey::Named(WinitNamed::Shift);
        let mut raw = press(&shift, &shift, KeyCode::ShiftLeft);
        raw.location = WinitLocation::Left;
        let ev = convert(&raw, ModifiersState::empty(), true).unwrap();
        assert_eq!(ev.mods, Modifiers::SHIFT);
        assert_eq!(ev.location, KeyLocation::Left);
        assert!(is_modifier(&ev));
        raw.state = ElementState::Released;
        let ev = convert(&raw, ModifiersState::SHIFT, true).unwrap();
        assert_eq!(ev.mods, Modifiers::empty());
        assert_eq!(ev.state, KeyState::Release);
    }

    #[test]
    fn keypad_digits_keep_their_location() {
        let (logical, unmodified) = (ch("5"), ch("5"));
        let mut raw = press(&logical, &unmodified, KeyCode::Numpad5);
        raw.location = WinitLocation::Numpad;
        raw.repeat = true;
        let ev = convert(&raw, ModifiersState::empty(), true).unwrap();
        assert_eq!(ev.key, Key::Char('5'));
        assert_eq!(ev.location, KeyLocation::Numpad);
        assert_eq!(ev.state, KeyState::Repeat);
    }

    #[test]
    fn keypad_keys_that_type_show_num_lock() {
        let one = ch("1");
        let mut digit = press(&one, &one, KeyCode::Numpad1);
        digit.location = WinitLocation::Numpad;
        assert!(num_lock_shown(&digit));
        // Num Lock off: the key is End.
        let end = WinitKey::Named(WinitNamed::End);
        let mut nav = press(&end, &end, KeyCode::Numpad1);
        nav.location = WinitLocation::Numpad;
        assert!(!num_lock_shown(&nav));
        // The 1 of the main keyboard.
        assert!(!num_lock_shown(&press(&one, &one, KeyCode::Digit1)));
        // With Num Lock on, a keypad digit types its digit even after an
        // application turned the application keypad on (smkx).
        let mut term = meltty_term::Terminal::new(
            meltty_term::TermSize::new(20, 2),
            meltty_term::TermConfig::default(),
        );
        term.advance(b"\x1b[?1h\x1b=");
        let mut key = convert(&digit, ModifiersState::empty(), true).unwrap();
        key.mods.set(Modifiers::NUM_LOCK, num_lock_shown(&digit));
        let mut out = Vec::new();
        meltty_input::encode_key(&key, &term.keyboard_modes(), &mut out);
        assert_eq!(out, b"1");
    }

    #[test]
    fn letters_in_the_other_case_show_caps_lock() {
        let (upper, lower) = (ch("A"), ch("a"));
        let caps_a = press(&upper, &lower, KeyCode::KeyA);
        assert!(caps_lock_shown(&caps_a, ModifiersState::empty()));
        assert!(caps_lock_shown(&caps_a, ModifiersState::CONTROL));
        assert!(!caps_lock_shown(&caps_a, ModifiersState::SHIFT));
        let a = press(&lower, &lower, KeyCode::KeyA);
        assert!(!caps_lock_shown(&a, ModifiersState::empty()));
        assert!(caps_lock_shown(&a, ModifiersState::SHIFT));
        // Not a letter, or a letter AltGr typed.
        let one = ch("1");
        assert!(!caps_lock_shown(
            &press(&one, &one, KeyCode::Digit1),
            ModifiersState::empty()
        ));
        let ogonek = ch("Ą");
        assert!(!caps_lock_shown(
            &press(&ogonek, &lower, KeyCode::KeyA),
            ModifiersState::empty()
        ));
        // The kitty keyboard protocol reports the lock: report all keys
        // (CSI > 8 u) sends Caps Lock a as `CSI 97 ; 65 u`, and ctrl+a with
        // disambiguate (CSI > 1 u) as `CSI 97 ; 69 u`.
        let mut caps_a = caps_a;
        caps_a.text = Some("A");
        for (setup, mods, want) in [
            (
                &b"\x1b[>8u"[..],
                ModifiersState::empty(),
                &b"\x1b[97;65u"[..],
            ),
            (b"\x1b[>1u", ModifiersState::CONTROL, b"\x1b[97;69u"),
        ] {
            let mut term = meltty_term::Terminal::new(
                meltty_term::TermSize::new(20, 2),
                meltty_term::TermConfig::default(),
            );
            term.advance(setup);
            let mut key = convert(&caps_a, mods, true).unwrap();
            key.mods
                .set(Modifiers::CAPS_LOCK, caps_lock_shown(&caps_a, mods));
            let mut out = Vec::new();
            meltty_input::encode_key(&key, &term.keyboard_modes(), &mut out);
            assert_eq!(out, want);
        }
    }

    /// The bytes a key sends to a terminal that received `setup`.
    fn encoded(setup: &[u8], raw: &RawKey<'_>, mods: ModifiersState) -> Vec<u8> {
        let mut term = meltty_term::Terminal::new(
            meltty_term::TermSize::new(20, 2),
            meltty_term::TermConfig::default(),
        );
        term.advance(setup);
        let key = convert(raw, mods, true).unwrap();
        let mut out = Vec::new();
        meltty_input::encode_key(&key, &term.keyboard_modes(), &mut out);
        out
    }

    #[test]
    fn keys_follow_the_terminal_keyboard_modes() {
        let (logical, unmodified) = (ch("c"), ch("c"));
        let mut ctrl_c = press(&logical, &unmodified, KeyCode::KeyC);
        ctrl_c.text = Some("c");
        assert_eq!(encoded(b"", &ctrl_c, ModifiersState::CONTROL), b"\x03");
        // Kitty keyboard protocol, disambiguate (CSI > 1 u).
        assert_eq!(
            encoded(b"\x1b[>1u", &ctrl_c, ModifiersState::CONTROL),
            b"\x1b[99;5u"
        );
        let escape = WinitKey::Named(WinitNamed::Escape);
        let esc = press(&escape, &escape, KeyCode::Escape);
        assert_eq!(encoded(b"", &esc, ModifiersState::empty()), b"\x1b");
        assert_eq!(
            encoded(b"\x1b[>1u", &esc, ModifiersState::empty()),
            b"\x1b[27u"
        );
        // Application cursor keys (DECCKM).
        let up = WinitKey::Named(WinitNamed::ArrowUp);
        let up = press(&up, &up, KeyCode::ArrowUp);
        assert_eq!(
            encoded(b"\x1b[?1h", &up, ModifiersState::empty()),
            b"\x1bOA"
        );
    }

    #[test]
    fn swallowed_releases() {
        let mut keys = SwallowedKeys::default();
        let k = PhysicalKey::Code(KeyCode::KeyD);
        keys.swallow(k);
        assert!(keys.contains(k));
        assert!(keys.take(k));
        assert!(!keys.take(k));
    }
}
