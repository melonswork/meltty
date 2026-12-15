//! The global hotkey (`hotkey`): a key combo that shows and hides meltty
//! from any app.
//!
//! Registered through the `global-hotkey` crate: Carbon hot keys on
//! macOS, a key grab on the X11 root window on Linux. Wayland gives apps
//! no global hotkeys (the compositor owns the keyboard), so it is not
//! registered there. A press reaches the event loop as a user event; the
//! app then brings its windows to the front, or hides them when meltty
//! already has the focus.

use global_hotkey::hotkey::{Code, HotKey, Modifiers as HotMods};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use meltty_input::{Key, KeyCombo, Modifiers, NamedKey};

/// The registered hotkey.
pub struct Hotkey {
    manager: GlobalHotKeyManager,
    registered: Option<(String, HotKey)>,
}

impl std::fmt::Debug for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hotkey")
            .field("registered", &self.registered.as_ref().map(|(s, _)| s))
            .finish_non_exhaustive()
    }
}

impl Hotkey {
    /// The hotkey machinery, calling `on_press` (from any thread) when a
    /// registered hotkey is pressed. `None` where it is not available.
    pub fn new(on_press: impl Fn() + Send + Sync + 'static) -> Option<Hotkey> {
        let manager = match GlobalHotKeyManager::new() {
            Ok(manager) => manager,
            Err(e) => {
                log::warn!("hotkey: not available: {e}");
                return None;
            }
        };
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state() == HotKeyState::Pressed {
                on_press();
            }
        }));
        Some(Hotkey {
            manager,
            registered: None,
        })
    }

    /// Register `combo` (keybinding syntax, as validated by the config;
    /// empty for none) in place of the previous one.
    pub fn set(&mut self, combo: &str) {
        if self.registered.as_ref().map(|(s, _)| s.as_str()) == Some(combo) {
            return;
        }
        if let Some((name, old)) = self.registered.take()
            && let Err(e) = self.manager.unregister(old)
        {
            log::warn!("hotkey {name}: cannot unregister: {e}");
        }
        if combo.is_empty() {
            return;
        }
        let Some(hotkey) = combo.parse().ok().and_then(hotkey_of) else {
            log::warn!("hotkey {combo}: this key cannot be a global hotkey");
            return;
        };
        match self.manager.register(hotkey) {
            Ok(()) => {
                log::info!("hotkey {combo} registered");
                self.registered = Some((combo.to_owned(), hotkey));
            }
            Err(e) => log::warn!("hotkey {combo}: cannot register: {e}"),
        }
    }
}

/// The `global-hotkey` form of `combo`, if its key has a fixed position
/// (letters, digits, US punctuation, function and editing keys).
fn hotkey_of(combo: KeyCombo) -> Option<HotKey> {
    let mut mods = HotMods::empty();
    for (ours, theirs) in [
        (Modifiers::SHIFT, HotMods::SHIFT),
        (Modifiers::ALT, HotMods::ALT),
        (Modifiers::CTRL, HotMods::CONTROL),
        (Modifiers::SUPER, HotMods::META),
    ] {
        if combo.mods.contains(ours) {
            mods |= theirs;
        }
    }
    if combo.mods.intersects(Modifiers::HYPER | Modifiers::META) {
        return None;
    }
    let code = match combo.key {
        Key::Char(c) => char_code(c)?,
        Key::Named(named) => named_code(named)?,
    };
    Some(HotKey::new(Some(mods), code))
}

fn char_code(c: char) -> Option<Code> {
    use Code::*;
    const LETTERS: [Code; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [Code; 10] = [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ];
    Some(match c {
        'a'..='z' => LETTERS[(c as u8 - b'a') as usize],
        '0'..='9' => DIGITS[(c as u8 - b'0') as usize],
        ' ' => Space,
        '`' => Backquote,
        '-' => Minus,
        '=' => Equal,
        '[' => BracketLeft,
        ']' => BracketRight,
        '\\' => Backslash,
        ';' => Semicolon,
        '\'' => Quote,
        ',' => Comma,
        '.' => Period,
        '/' => Slash,
        _ => return None,
    })
}

fn named_code(key: NamedKey) -> Option<Code> {
    use Code::*;
    const F: [Code; 24] = [
        F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20,
        F21, F22, F23, F24,
    ];
    Some(match key {
        NamedKey::F(n) => *F.get(usize::from(n).checked_sub(1)?)?,
        NamedKey::Escape => Escape,
        NamedKey::Enter => Enter,
        NamedKey::Tab => Tab,
        NamedKey::Backspace => Backspace,
        NamedKey::Insert => Insert,
        NamedKey::Delete => Delete,
        NamedKey::ArrowLeft => ArrowLeft,
        NamedKey::ArrowRight => ArrowRight,
        NamedKey::ArrowUp => ArrowUp,
        NamedKey::ArrowDown => ArrowDown,
        NamedKey::PageUp => PageUp,
        NamedKey::PageDown => PageDown,
        NamedKey::Home => Home,
        NamedKey::End => End,
        NamedKey::Pause => Pause,
        NamedKey::PrintScreen => PrintScreen,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hotkey(s: &str) -> Option<HotKey> {
        hotkey_of(s.parse().unwrap())
    }

    #[test]
    fn combos_become_hotkeys() {
        assert_eq!(
            hotkey("ctrl+grave"),
            Some(HotKey::new(Some(HotMods::CONTROL), Code::Backquote))
        );
        assert_eq!(
            hotkey("cmd+shift+t"),
            Some(HotKey::new(
                Some(HotMods::META | HotMods::SHIFT),
                Code::KeyT
            ))
        );
        assert_eq!(hotkey("f12"), Some(HotKey::new(None, Code::F12)));
        assert_eq!(
            hotkey("alt+space"),
            Some(HotKey::new(Some(HotMods::ALT), Code::Space))
        );
        assert_eq!(
            hotkey("ctrl+0"),
            Some(HotKey::new(Some(HotMods::CONTROL), Code::Digit0))
        );
    }

    #[test]
    fn keys_without_a_fixed_position_are_refused() {
        assert_eq!(hotkey("ctrl+~"), None);
        assert_eq!(hotkey("ctrl+ä"), None);
        assert_eq!(hotkey("hyper+a"), None);
    }
}
