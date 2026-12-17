//! The keybinding table: default bindings per platform (ADR 0005), user
//! overrides and lookup of key events.

use std::collections::BTreeMap;

use meltty_input::{Key, KeyCombo, KeyEvent, KeyState, Modifiers};

use crate::action::Action;
use crate::platform::Platform;

/// A key combo bound to an action.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Binding {
    /// The combo as written in the config (normalized: lowercase letters,
    /// no lock modifiers).
    pub combo: KeyCombo,
    /// What the combo does.
    pub action: Action,
}

/// The effective keybinding table.
///
/// Built from the platform defaults (unless the user turned inheritance
/// off) plus the user's `[keybindings]`. A combo can also be explicitly
/// *unbound* (`"none"`): then the key goes to the terminal as normal input
/// and lower-priority matches are not tried.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Keybindings {
    /// `None` marks an explicitly unbound combo.
    map: BTreeMap<KeyCombo, Option<Binding>>,
}

impl Keybindings {
    /// A table without any binding.
    pub fn empty() -> Keybindings {
        Keybindings::default()
    }

    /// The default bindings of `platform` (ADR 0005).
    pub fn defaults(platform: Platform) -> Keybindings {
        let mut table = Keybindings::empty();
        for binding in default_bindings(platform) {
            table.bind(binding.combo, binding.action);
        }
        table
    }

    /// Bind `combo` to `action`, replacing any earlier binding or unbinding.
    pub fn bind(&mut self, combo: KeyCombo, action: Action) {
        let combo = normalize(combo);
        self.map.insert(combo, Some(Binding { combo, action }));
    }

    /// Mark `combo` as unbound: it is passed to the terminal even if a
    /// default (or a shifted/base-layout match) would otherwise trigger.
    pub fn unbind(&mut self, combo: KeyCombo) {
        self.map.insert(normalize(combo), None);
    }

    /// The binding for exactly this combo.
    pub fn get(&self, combo: &KeyCombo) -> Option<&Binding> {
        self.map.get(&normalize(*combo)).and_then(Option::as_ref)
    }

    /// Whether `combo` was explicitly unbound with `"none"`.
    pub fn is_unbound(&self, combo: &KeyCombo) -> bool {
        matches!(self.map.get(&normalize(*combo)), Some(None))
    }

    /// The binding a key event triggers, if any.
    ///
    /// Candidates are tried in a fixed order and the first combo present
    /// in the table decides, so the result is deterministic when several
    /// combos match one event:
    ///
    /// 1. the exact key with exactly the held modifiers
    ///    (`cmd+shift+=` for Command-Shift-= on a US layout);
    /// 2. the shifted character with Shift consumed (`cmd+plus`);
    /// 3. the US-layout key at the same physical position (`ctrl+shift+c`
    ///    pressed on a Cyrillic layout), for keys that type a non-ASCII
    ///    character and the number row only
    ///    ([`KeyEvent::binding_base_layout`]).
    ///
    /// Each candidate is confirmed with [`KeyCombo::matches`]. An unbound
    /// (`"none"`) combo stops the search and yields `None`. Release events
    /// never match.
    pub fn lookup(&self, ev: &KeyEvent) -> Option<&Binding> {
        if ev.state == KeyState::Release {
            return None;
        }
        let mods = ev.mods.bindable();
        let exact = Some(KeyCombo::new(ev.key, mods));
        let shifted = match ev.shifted {
            Some(c) if mods.contains(Modifiers::SHIFT) => Some(KeyCombo {
                key: Key::Char(c),
                mods: mods - Modifiers::SHIFT,
            }),
            _ => None,
        };
        let base = ev
            .binding_base_layout()
            .map(|c| KeyCombo::new(Key::Char(c), mods));
        for candidate in [exact, shifted, base].into_iter().flatten() {
            if let Some(slot) = self.map.get(&candidate)
                && candidate.matches(ev)
            {
                return slot.as_ref();
            }
        }
        None
    }

    /// All bindings, ordered by combo.
    pub fn iter(&self) -> impl Iterator<Item = &Binding> {
        self.map.values().flatten()
    }

    /// The combos bound to `action`, ordered by combo (for menus and
    /// hints).
    pub fn combos_for<'a>(&'a self, action: &'a Action) -> impl Iterator<Item = KeyCombo> + 'a {
        self.iter()
            .filter(move |b| &b.action == action)
            .map(|b| b.combo)
    }

    /// Number of bindings (unbound combos not counted).
    pub fn len(&self) -> usize {
        self.iter().count()
    }

    /// Whether there are no bindings.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn normalize(combo: KeyCombo) -> KeyCombo {
    KeyCombo::new(combo.key, combo.mods)
}

/// Format a combo the way it is written in the config, with the modifier
/// names and order of `platform` (`cmd+shift+d` on macOS, `super` on
/// Linux) and readable
/// names for keys that would be awkward in TOML (`plus`, `minus`, `space`).
///
/// The result always parses back to the same combo.
pub fn format_combo(combo: &KeyCombo, platform: Platform) -> String {
    // ADR 0005 spelling: Command first on macOS ("cmd+shift+d"), Super
    // last elsewhere ("ctrl+shift+super+x").
    let order: [(Modifiers, &str); 6] = match platform {
        Platform::MacOs => [
            (Modifiers::SUPER, "cmd"),
            (Modifiers::CTRL, "ctrl"),
            (Modifiers::ALT, "alt"),
            (Modifiers::SHIFT, "shift"),
            (Modifiers::HYPER, "hyper"),
            (Modifiers::META, "meta"),
        ],
        Platform::Linux => [
            (Modifiers::CTRL, "ctrl"),
            (Modifiers::ALT, "alt"),
            (Modifiers::SHIFT, "shift"),
            (Modifiers::SUPER, "super"),
            (Modifiers::HYPER, "hyper"),
            (Modifiers::META, "meta"),
        ],
    };
    let mut out = String::new();
    for (m, name) in order {
        if combo.mods.contains(m) {
            out.push_str(name);
            out.push('+');
        }
    }
    match combo.key {
        Key::Char('+') => out.push_str("plus"),
        Key::Char('-') => out.push_str("minus"),
        Key::Char(' ') => out.push_str("space"),
        Key::Char(c) if !c.is_control() => out.push(c),
        // Named keys and odd characters: the input crate's spelling.
        key => out.push_str(&KeyCombo::new(key, Modifiers::empty()).to_string()),
    }
    out
}

/// The default bindings of `platform`, in documentation order: the
/// bindings shared by both platforms first, then the platform's own.
pub fn default_bindings(platform: Platform) -> Vec<Binding> {
    let mut all = common_defaults();
    all.extend(match platform {
        Platform::MacOs => macos_defaults(),
        Platform::Linux => linux_defaults(),
    });
    all
}

/// Build bindings from `(combo, action)` pairs written in this file.
fn table(entries: Vec<(&str, Action)>) -> Vec<Binding> {
    entries
        .into_iter()
        .map(|(combo, action)| Binding {
            // Invariant: every default combo is a valid literal; the
            // `defaults_parse` tests cover each one.
            combo: combo.parse().expect("default keybinding combo parses"),
            action,
        })
        .collect()
}

/// Bindings on both platforms: Terminator's set (ADR 0005).
pub(crate) fn common_defaults() -> Vec<Binding> {
    use Action::*;
    table(vec![
        ("ctrl+shift+o", SplitDown),
        ("ctrl+shift+e", SplitRight),
        ("ctrl+shift+w", ClosePane),
        ("ctrl+shift+t", NewTab),
        ("ctrl+shift+i", NewWindow),
        ("ctrl+shift+q", CloseWindow),
        ("ctrl+shift+x", ToggleZoom),
        ("ctrl+shift+z", ToggleZoom),
        ("ctrl+shift+c", Copy),
        ("ctrl+shift+v", Paste),
        ("ctrl+shift+f", Find),
        ("ctrl+shift+left", ResizePaneLeft),
        ("ctrl+shift+right", ResizePaneRight),
        ("ctrl+shift+up", ResizePaneUp),
        ("ctrl+shift+down", ResizePaneDown),
        ("ctrl+shift+n", NextPane),
        ("ctrl+shift+p", PreviousPane),
        ("ctrl+pagedown", NextTab),
        ("ctrl+pageup", PreviousTab),
        ("ctrl+shift+pagedown", MoveTabRight),
        ("ctrl+shift+pageup", MoveTabLeft),
        ("shift+pageup", ScrollPageUp),
        ("shift+pagedown", ScrollPageDown),
        ("ctrl+shift+r", ResetTerminal),
        ("ctrl+shift+g", ResetAndClear),
        ("f11", ToggleFullscreen),
    ])
}

/// Linux only: Terminator's pane focus on Alt+arrows, the rest of its
/// set, the keys other Linux terminals share and keys for what macOS
/// binds to Command (GNOME Terminal's and Konsole's where they have one).
pub(crate) fn linux_defaults() -> Vec<Binding> {
    use Action::*;
    table(vec![
        ("alt+left", FocusPaneLeft),
        ("alt+right", FocusPaneRight),
        ("alt+up", FocusPaneUp),
        ("alt+down", FocusPaneDown),
        // Terminator's other pane keys: macOS apps go through tabs on
        // these.
        ("ctrl+tab", NextPane),
        ("ctrl+shift+tab", PreviousPane),
        // Terminator's font size. macOS has it on Command and leaves
        // these to programs (ctrl+- is undo in readline and Emacs).
        ("ctrl+plus", IncreaseFontSize),
        ("ctrl+equal", IncreaseFontSize),
        ("ctrl+minus", DecreaseFontSize),
        ("ctrl+0", ResetFontSize),
        // Not Terminator's super+r and shift+super+r for rotate_panes:
        // KDE Plasma's Spectacle records the screen on Meta+R, and GNOME
        // opens its screencast UI on their ctrl+alt+shift+r twin.
        ("super+t", ToggleBroadcastInput),
        ("ctrl+alt+a", RenameTab),
        ("ctrl+alt+shift+x", RenamePane),
        ("ctrl+shift+a", SelectAll),
        ("shift+insert", PasteSelection),
        ("ctrl+shift+k", ClearScrollback),
        ("ctrl+alt+shift+o", OpenScrollback),
        ("ctrl+shift+home", ScrollToTop),
        ("ctrl+shift+end", ScrollToBottom),
        ("alt+shift+up", JumpToPreviousPrompt),
        ("alt+shift+down", JumpToNextPrompt),
        ("alt+shift+a", SelectLastCommandOutput),
        ("alt+shift+m", SetMark),
        ("ctrl+shift+space", CopyMode),
        ("ctrl+shift+j", QuickSelect),
        ("ctrl+shift+h", PasteHistory),
        ("ctrl+shift+d", ToggleTimestamps),
        // Not ctrl+alt+letter: programs get those as ESC ^letter
        // (Emacs's C-M-f, C-M-z). The palette is on super+p, Super
        // standing in for macOS's Command, and also on ctrl+alt+shift+p,
        // because GNOME and KDE Plasma switch displays with super+p and
        // take it first (ctrl+shift+p is Terminator's previous pane).
        // Likewise jumping to a session: KDE Plasma and Ubuntu open the
        // file manager with super+e; and find in all panes, on iTerm2's
        // cmd+shift+f with Super for Command, and on g for globally as
        // ctrl+alt+shift+f is the password manager.
        ("ctrl+alt+shift+z", UndoClose),
        ("ctrl+alt+shift+f", PasswordManager),
        ("super+shift+f", FindInAllPanes),
        ("ctrl+alt+shift+g", FindInAllPanes),
        ("super+p", CommandPalette),
        ("ctrl+alt+shift+p", CommandPalette),
        ("super+e", JumpToSession),
        ("ctrl+alt+shift+e", JumpToSession),
        ("alt+1", GotoTab(1)),
        ("alt+2", GotoTab(2)),
        ("alt+3", GotoTab(3)),
        ("alt+4", GotoTab(4)),
        ("alt+5", GotoTab(5)),
        ("alt+6", GotoTab(6)),
        ("alt+7", GotoTab(7)),
        ("alt+8", GotoTab(8)),
        ("alt+9", GotoTab(9)),
        ("ctrl+,", OpenSettings),
        ("ctrl+shift+,", OpenConfigFile),
        // The keyboard's Menu key and GTK's and Windows' shift+f10.
        ("menu", ContextMenu),
        ("shift+f10", ContextMenu),
    ])
}

/// macOS only: natural text editing and iTerm2 conventions.
pub(crate) fn macos_defaults() -> Vec<Binding> {
    use Action::*;
    let text = |s: &str| SendText(s.to_owned());
    table(vec![
        // Ctrl-A and Ctrl-E at a shell, Home and End in full-screen
        // programs (vim's Ctrl-A inserts the last text typed).
        ("cmd+left", LineStart),
        ("cmd+right", LineEnd),
        ("alt+left", text("\u{1b}b")),
        ("alt+right", text("\u{1b}f")),
        ("alt+backspace", text("\u{1b}\u{7f}")),
        ("cmd+backspace", text("\u{15}")),
        ("alt+delete", text("\u{1b}d")),
        ("cmd+c", Copy),
        ("cmd+v", Paste),
        ("cmd+a", SelectAll),
        ("cmd+t", NewTab),
        ("cmd+n", NewWindow),
        ("cmd+w", ClosePane),
        ("cmd+d", SplitRight),
        ("cmd+shift+d", SplitDown),
        ("cmd+alt+left", FocusPaneLeft),
        ("cmd+alt+right", FocusPaneRight),
        ("cmd+alt+up", FocusPaneUp),
        ("cmd+alt+down", FocusPaneDown),
        ("cmd+[", PreviousPane),
        ("cmd+]", NextPane),
        ("cmd+shift+[", PreviousTab),
        ("cmd+shift+]", NextTab),
        // Like every macOS app with tabs (Terminal, iTerm2, Safari).
        ("ctrl+tab", NextTab),
        ("ctrl+shift+tab", PreviousTab),
        // iTerm2's; a MacBook has PageUp and PageDown only with fn.
        ("cmd+shift+left", MoveTabLeft),
        ("cmd+shift+right", MoveTabRight),
        ("cmd+1", GotoTab(1)),
        ("cmd+2", GotoTab(2)),
        ("cmd+3", GotoTab(3)),
        ("cmd+4", GotoTab(4)),
        ("cmd+5", GotoTab(5)),
        ("cmd+6", GotoTab(6)),
        ("cmd+7", GotoTab(7)),
        ("cmd+8", GotoTab(8)),
        ("cmd+9", GotoTab(9)),
        ("cmd+shift+enter", ToggleZoom),
        ("cmd+ctrl+left", ResizePaneLeft),
        ("cmd+ctrl+right", ResizePaneRight),
        ("cmd+ctrl+up", ResizePaneUp),
        ("cmd+ctrl+down", ResizePaneDown),
        ("cmd+alt+shift+left", SwapPaneLeft),
        ("cmd+alt+shift+right", SwapPaneRight),
        ("cmd+alt+shift+up", SwapPaneUp),
        ("cmd+alt+shift+down", SwapPaneDown),
        ("cmd+f", Find),
        ("cmd+g", FindNext),
        ("cmd+shift+g", FindPrevious),
        ("cmd+shift+f", FindInAllPanes),
        ("cmd+k", ClearScrollback),
        ("cmd+shift+o", OpenScrollback),
        ("cmd+up", ScrollLineUp),
        ("cmd+down", ScrollLineDown),
        ("cmd+home", ScrollToTop),
        ("cmd+end", ScrollToBottom),
        ("cmd+plus", IncreaseFontSize),
        ("cmd+equal", IncreaseFontSize),
        ("cmd+minus", DecreaseFontSize),
        ("cmd+0", ResetFontSize),
        ("cmd+shift+up", JumpToPreviousPrompt),
        ("cmd+shift+down", JumpToNextPrompt),
        ("cmd+shift+a", SelectLastCommandOutput),
        ("cmd+shift+m", SetMark),
        ("cmd+shift+c", CopyMode),
        ("cmd+shift+j", QuickSelect),
        ("cmd+shift+h", PasteHistory),
        ("cmd+shift+e", ToggleTimestamps),
        ("cmd+z", UndoClose),
        ("cmd+alt+f", PasswordManager),
        ("cmd+p", CommandPalette),
        ("cmd+e", JumpToSession),
        ("cmd+alt+i", ToggleBroadcastInput),
        ("cmd+shift+i", RenameTab),
        ("cmd+i", RenamePane),
        ("cmd+ctrl+f", ToggleFullscreen),
        ("cmd+m", Minimize),
        ("cmd+,", OpenSettings),
        ("cmd+alt+,", OpenConfigFile),
        ("cmd+h", Hide),
        ("cmd+alt+h", HideOthers),
        ("cmd+q", Quit),
    ])
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use meltty_input::NamedKey;

    use super::*;

    fn combo(s: &str) -> KeyCombo {
        s.parse().unwrap()
    }

    fn ev(key: Key, mods: Modifiers) -> KeyEvent {
        KeyEvent {
            key,
            mods,
            ..Default::default()
        }
    }

    fn ch(c: char, mods: Modifiers) -> KeyEvent {
        ev(Key::Char(c), mods)
    }

    fn named(k: NamedKey, mods: Modifiers) -> KeyEvent {
        ev(Key::Named(k), mods)
    }

    const CMD: Modifiers = Modifiers::SUPER;
    const CTRL: Modifiers = Modifiers::CTRL;
    const SHIFT: Modifiers = Modifiers::SHIFT;
    const ALT: Modifiers = Modifiers::ALT;

    fn action(table: &Keybindings, e: &KeyEvent) -> Option<Action> {
        table.lookup(e).map(|b| b.action.clone())
    }

    #[test]
    fn defaults_parse_and_have_no_duplicate_combos() {
        for platform in Platform::ALL {
            let all = default_bindings(platform);
            let unique: HashSet<_> = all.iter().map(|b| b.combo).collect();
            assert_eq!(unique.len(), all.len(), "{platform}: duplicate combo");
            assert_eq!(Keybindings::defaults(platform).len(), all.len());
        }
    }

    /// The key press on a US layout that types `combo`: a shifted
    /// symbol (`cmd+plus`) is its key with Shift (`cmd+shift+=`).
    fn us_press(combo: KeyCombo) -> KeyEvent {
        const PAIRS: &str = "`~1!2@3#4$5%6^7&8*9(0)-_=+[{]}\\|;:'\",<.>/?";
        let pairs: Vec<char> = PAIRS.chars().collect();
        let shift_of = |c: char| {
            if c.is_ascii_lowercase() {
                return Some(c.to_ascii_uppercase());
            }
            pairs.chunks(2).find(|p| p[0] == c).map(|p| p[1])
        };
        let Key::Char(c) = combo.key else {
            return ev(combo.key, combo.mods);
        };
        let mut press = match pairs.chunks(2).find(|p| p[1] == c) {
            Some(p) => ch(p[0], combo.mods | SHIFT),
            None => ch(c, combo.mods),
        };
        if let Key::Char(key) = press.key {
            press.shifted = shift_of(key);
        }
        press
    }

    #[test]
    fn no_default_binding_shadows_another() {
        // Pressing each default combo on a US layout runs its own action:
        // no other default (a shifted symbol, `cmd+plus` against
        // `cmd+shift+=`; a combo written two ways) takes the key first.
        for platform in Platform::ALL {
            let table = Keybindings::defaults(platform);
            for binding in default_bindings(platform) {
                let press = us_press(binding.combo);
                assert_eq!(
                    action(&table, &press),
                    Some(binding.action.clone()),
                    "{platform}: {} is taken by another binding",
                    format_combo(&binding.combo, platform),
                );
            }
        }
        // The check sees a shadowed binding.
        let mut t = Keybindings::defaults(Platform::MacOs);
        t.bind(combo("cmd+{"), Action::NextTab);
        let press = us_press(combo("cmd+{"));
        assert_eq!(action(&t, &press), Some(Action::PreviousTab));
    }

    #[test]
    fn linux_defaults_follow_adr_0005() {
        let t = Keybindings::defaults(Platform::Linux);
        let get = |s: &str| t.get(&combo(s)).map(|b| b.action.clone());
        use Action::*;
        for (keys, want) in [
            ("ctrl+shift+o", SplitDown),
            ("ctrl+shift+e", SplitRight),
            ("ctrl+shift+w", ClosePane),
            ("ctrl+shift+t", NewTab),
            ("ctrl+shift+i", NewWindow),
            ("ctrl+shift+q", CloseWindow),
            ("ctrl+shift+x", ToggleZoom),
            ("ctrl+shift+z", ToggleZoom),
            ("ctrl+shift+c", Copy),
            ("ctrl+shift+v", Paste),
            ("ctrl+shift+f", Find),
            ("ctrl+shift+left", ResizePaneLeft),
            ("ctrl+shift+right", ResizePaneRight),
            ("ctrl+shift+up", ResizePaneUp),
            ("ctrl+shift+down", ResizePaneDown),
            ("ctrl+shift+n", NextPane),
            ("ctrl+shift+p", PreviousPane),
            ("ctrl+tab", NextPane),
            ("ctrl+shift+tab", PreviousPane),
            ("ctrl+pagedown", NextTab),
            ("ctrl+pageup", PreviousTab),
            ("ctrl+shift+pagedown", MoveTabRight),
            ("ctrl+shift+pageup", MoveTabLeft),
            ("ctrl+plus", IncreaseFontSize),
            ("ctrl+equal", IncreaseFontSize),
            ("ctrl+minus", DecreaseFontSize),
            ("ctrl+0", ResetFontSize),
            ("shift+pageup", ScrollPageUp),
            ("shift+pagedown", ScrollPageDown),
            ("ctrl+shift+r", ResetTerminal),
            ("ctrl+shift+g", ResetAndClear),
            ("f11", ToggleFullscreen),
            ("alt+left", FocusPaneLeft),
            ("alt+right", FocusPaneRight),
            ("alt+up", FocusPaneUp),
            ("alt+down", FocusPaneDown),
            ("super+t", ToggleBroadcastInput),
            ("ctrl+alt+a", RenameTab),
            ("ctrl+alt+shift+x", RenamePane),
            ("ctrl+shift+r", ResetTerminal),
            ("ctrl+shift+a", SelectAll),
            ("shift+insert", PasteSelection),
            ("ctrl+shift+k", ClearScrollback),
            ("ctrl+alt+shift+o", OpenScrollback),
            ("ctrl+shift+home", ScrollToTop),
            ("ctrl+shift+end", ScrollToBottom),
            ("alt+shift+up", JumpToPreviousPrompt),
            ("alt+shift+down", JumpToNextPrompt),
            ("alt+shift+a", SelectLastCommandOutput),
            ("alt+shift+m", SetMark),
            ("ctrl+shift+space", CopyMode),
            ("ctrl+shift+j", QuickSelect),
            ("ctrl+shift+h", PasteHistory),
            ("ctrl+shift+d", ToggleTimestamps),
            ("ctrl+alt+shift+z", UndoClose),
            ("ctrl+alt+shift+f", PasswordManager),
            ("super+shift+f", FindInAllPanes),
            ("ctrl+alt+shift+g", FindInAllPanes),
            ("super+p", CommandPalette),
            ("ctrl+alt+shift+p", CommandPalette),
            ("super+e", JumpToSession),
            ("ctrl+alt+shift+e", JumpToSession),
            ("alt+1", GotoTab(1)),
            ("alt+9", GotoTab(9)),
            ("ctrl+,", OpenSettings),
            ("ctrl+shift+,", OpenConfigFile),
            ("menu", ContextMenu),
            ("shift+f10", ContextMenu),
        ] {
            assert_eq!(get(keys), Some(want), "{keys}");
        }
        assert_eq!(t.len(), 74);
        // Super is left to the desktop but for Terminator's broadcast
        // toggle, the palette, jumping to a session and finding in all
        // panes, Super standing in for macOS's Command (GNOME and KDE
        // Plasma take super+p, KDE and Ubuntu super+e; the ctrl+alt+shift
        // keys are there for them).
        for keys in ["super+r", "shift+super+r", "ctrl+alt+shift+r"] {
            assert_eq!(get(keys), None, "{keys}: the desktops record the screen");
        }
        let super_combos: HashSet<_> = t
            .iter()
            .filter(|b| b.combo.mods.contains(Modifiers::SUPER))
            .map(|b| b.combo)
            .collect();
        assert_eq!(
            super_combos,
            HashSet::from([
                combo("super+t"),
                combo("super+p"),
                combo("super+e"),
                combo("super+shift+f"),
            ])
        );
    }

    #[test]
    fn linux_has_a_key_for_what_macos_binds() {
        let linux = Keybindings::defaults(Platform::Linux);
        let macos = Keybindings::defaults(Platform::MacOs);
        let missing: Vec<_> = macos
            .iter()
            .map(|b| &b.action)
            .filter(|a| {
                !matches!(
                    a,
                    // Text editing keys (PC keyboards have Home and End
                    // for line_start and line_end), line scrolling (the
                    // ctrl+shift+up/down of other terminals resize panes
                    // in Terminator), the search bar's own Enter and
                    // Shift+Enter, and macOS app conventions. Swapping
                    // panes has no Linux key: GNOME moves windows
                    // between workspaces with ctrl+alt+shift+arrows and
                    // super+shift+arrows, Terminator has none.
                    Action::SendText(_)
                        | Action::LineStart
                        | Action::LineEnd
                        | Action::SwapPaneLeft
                        | Action::SwapPaneRight
                        | Action::SwapPaneUp
                        | Action::SwapPaneDown
                        | Action::ScrollLineUp
                        | Action::ScrollLineDown
                        | Action::FindNext
                        | Action::FindPrevious
                        | Action::Minimize
                        | Action::Hide
                        | Action::HideOthers
                        | Action::Quit
                )
            })
            .filter(|a| linux.combos_for(a).next().is_none())
            .collect();
        assert!(missing.is_empty(), "no Linux key for {missing:?}");
    }

    #[test]
    fn macos_defaults_follow_adr_0005() {
        let t = Keybindings::defaults(Platform::MacOs);
        let get = |s: &str| t.get(&combo(s)).map(|b| b.action.clone());
        use Action::*;
        let text = |s: &str| Some(SendText(s.into()));
        assert_eq!(get("cmd+left"), Some(LineStart));
        assert_eq!(get("cmd+right"), Some(LineEnd));
        assert_eq!(get("alt+left"), text("\u{1b}b"));
        assert_eq!(get("alt+right"), text("\u{1b}f"));
        assert_eq!(get("alt+backspace"), text("\u{1b}\u{7f}"));
        assert_eq!(get("cmd+backspace"), text("\u{15}"));
        assert_eq!(get("alt+delete"), text("\u{1b}d"));
        // Programs get the font size keys of Linux (ctrl+- is undo).
        for keys in ["ctrl+plus", "ctrl+equal", "ctrl+minus", "ctrl+0"] {
            assert_eq!(get(keys), None, "{keys}");
        }
        for (keys, want) in [
            ("cmd+c", Copy),
            ("cmd+v", Paste),
            ("cmd+a", SelectAll),
            ("cmd+t", NewTab),
            ("cmd+n", NewWindow),
            ("cmd+w", ClosePane),
            ("cmd+d", SplitRight),
            ("cmd+shift+d", SplitDown),
            ("cmd+alt+left", FocusPaneLeft),
            ("cmd+alt+right", FocusPaneRight),
            ("cmd+alt+up", FocusPaneUp),
            ("cmd+alt+down", FocusPaneDown),
            ("cmd+[", PreviousPane),
            ("cmd+]", NextPane),
            ("cmd+shift+[", PreviousTab),
            ("cmd+shift+]", NextTab),
            ("ctrl+tab", NextTab),
            ("ctrl+shift+tab", PreviousTab),
            ("cmd+shift+left", MoveTabLeft),
            ("cmd+shift+right", MoveTabRight),
            ("cmd+shift+enter", ToggleZoom),
            ("cmd+ctrl+left", ResizePaneLeft),
            ("cmd+ctrl+right", ResizePaneRight),
            ("cmd+ctrl+up", ResizePaneUp),
            ("cmd+ctrl+down", ResizePaneDown),
            ("cmd+alt+shift+left", SwapPaneLeft),
            ("cmd+alt+shift+right", SwapPaneRight),
            ("cmd+alt+shift+up", SwapPaneUp),
            ("cmd+alt+shift+down", SwapPaneDown),
            ("cmd+f", Find),
            ("cmd+g", FindNext),
            ("cmd+shift+g", FindPrevious),
            ("cmd+shift+f", FindInAllPanes),
            ("cmd+k", ClearScrollback),
            ("cmd+shift+o", OpenScrollback),
            ("cmd+up", ScrollLineUp),
            ("cmd+down", ScrollLineDown),
            ("cmd+home", ScrollToTop),
            ("cmd+end", ScrollToBottom),
            ("cmd+plus", IncreaseFontSize),
            ("cmd+equal", IncreaseFontSize),
            ("cmd+minus", DecreaseFontSize),
            ("cmd+0", ResetFontSize),
            ("cmd+shift+up", JumpToPreviousPrompt),
            ("cmd+shift+down", JumpToNextPrompt),
            ("cmd+shift+a", SelectLastCommandOutput),
            ("cmd+shift+m", SetMark),
            ("cmd+shift+c", CopyMode),
            ("cmd+shift+j", QuickSelect),
            ("cmd+shift+h", PasteHistory),
            ("cmd+shift+e", ToggleTimestamps),
            ("cmd+z", UndoClose),
            ("cmd+alt+f", PasswordManager),
            ("cmd+p", CommandPalette),
            ("cmd+e", JumpToSession),
            ("cmd+alt+i", ToggleBroadcastInput),
            ("cmd+shift+i", RenameTab),
            ("cmd+i", RenamePane),
            ("cmd+ctrl+f", ToggleFullscreen),
            ("cmd+m", Minimize),
            ("cmd+,", OpenSettings),
            ("cmd+alt+,", OpenConfigFile),
            ("cmd+h", Hide),
            ("cmd+alt+h", HideOthers),
            ("cmd+q", Quit),
        ] {
            assert_eq!(get(keys), Some(want), "{keys}");
        }
        for n in 1..=9u16 {
            assert_eq!(get(&format!("cmd+{n}")), Some(GotoTab(n)));
        }
        // The Terminator set is there too.
        assert_eq!(get("ctrl+shift+o"), Some(SplitDown));
        assert_eq!(get("f11"), Some(ToggleFullscreen));
        // Alt+up/down are not pane focus on macOS (text navigation owns Alt).
        assert_eq!(get("alt+up"), None);
        assert_eq!(t.len(), 26 + 81);
    }

    #[test]
    fn lookup_exact_combo() {
        let t = Keybindings::defaults(Platform::MacOs);
        assert_eq!(action(&t, &ch('d', CMD)), Some(Action::SplitRight));
        let mut e = ch('d', CMD | SHIFT);
        e.shifted = Some('D');
        assert_eq!(action(&t, &e), Some(Action::SplitDown));
        assert_eq!(action(&t, &ch('d', CTRL)), None);
    }

    #[test]
    fn lookup_ignores_lock_modifiers_and_releases() {
        let t = Keybindings::defaults(Platform::Linux);
        let mut e = named(
            NamedKey::ArrowLeft,
            ALT | Modifiers::NUM_LOCK | Modifiers::CAPS_LOCK,
        );
        assert_eq!(action(&t, &e), Some(Action::FocusPaneLeft));
        e.state = KeyState::Repeat;
        assert_eq!(action(&t, &e), Some(Action::FocusPaneLeft));
        e.state = KeyState::Release;
        assert_eq!(action(&t, &e), None);
    }

    #[test]
    fn lookup_shifted_character() {
        // ctrl+shift+= on a US layout is ctrl+plus.
        let t = Keybindings::defaults(Platform::Linux);
        let mut e = ch('=', CTRL | SHIFT);
        e.shifted = Some('+');
        assert_eq!(action(&t, &e), Some(Action::IncreaseFontSize));
        // The numpad plus is matched exactly.
        assert_eq!(action(&t, &ch('+', CTRL)), Some(Action::IncreaseFontSize));
    }

    #[test]
    fn zoom_in_and_out_without_shift() {
        // Cmd+= and Ctrl+= zoom in, like Cmd+- and Ctrl+- zoom out.
        for (platform, mods) in [(Platform::MacOs, CMD), (Platform::Linux, CTRL)] {
            let t = Keybindings::defaults(platform);
            assert_eq!(
                action(&t, &ch('=', mods)),
                Some(Action::IncreaseFontSize),
                "{platform}"
            );
            assert_eq!(
                action(&t, &ch('-', mods)),
                Some(Action::DecreaseFontSize),
                "{platform}"
            );
        }
    }

    #[test]
    fn lookup_prefers_exact_over_shifted() {
        let mut t = Keybindings::empty();
        t.bind(combo("ctrl+plus"), Action::IncreaseFontSize);
        t.bind(combo("ctrl+shift+equal"), Action::ResetFontSize);
        let mut e = ch('=', CTRL | SHIFT);
        e.shifted = Some('+');
        assert_eq!(action(&t, &e), Some(Action::ResetFontSize));
    }

    #[test]
    fn lookup_prefers_shifted_over_base_layout() {
        // A layout where shift+key gives '+' and the US key at that
        // position is 'k'.
        let mut t = Keybindings::empty();
        t.bind(combo("ctrl+plus"), Action::IncreaseFontSize);
        t.bind(combo("ctrl+shift+k"), Action::ClearScrollback);
        let mut e = ch('ą', CTRL | SHIFT);
        e.shifted = Some('+');
        e.base_layout = Some('k');
        assert_eq!(action(&t, &e), Some(Action::IncreaseFontSize));
        e.shifted = None;
        assert_eq!(action(&t, &e), Some(Action::ClearScrollback));
    }

    #[test]
    fn lookup_base_layout_key() {
        // ctrl+shift+c on a Cyrillic layout.
        let t = Keybindings::defaults(Platform::Linux);
        let mut e = ch('с', CTRL | SHIFT);
        e.shifted = Some('С');
        e.base_layout = Some('c');
        assert_eq!(action(&t, &e), Some(Action::Copy));
    }

    #[test]
    fn lookup_base_layout_only_for_keys_that_cannot_stand_for_themselves() {
        // AZERTY: A is at the US Q, Z at the US W. They match as
        // themselves (cmd+a selects all, cmd+z undoes a close), never as
        // cmd+q or cmd+w.
        let mac = Keybindings::defaults(Platform::MacOs);
        let mut e = ch('a', CMD);
        e.base_layout = Some('q');
        assert_eq!(action(&mac, &e), Some(Action::SelectAll));
        let mut e = ch('z', CMD);
        e.base_layout = Some('w');
        assert_eq!(action(&mac, &e), Some(Action::UndoClose));
        let linux = Keybindings::defaults(Platform::Linux);
        let mut e = ch('a', CTRL | SHIFT);
        e.shifted = Some('A');
        e.base_layout = Some('q');
        assert_eq!(action(&linux, &e), Some(Action::SelectAll));
        // Dvorak: J is at the US C.
        let mut e = ch('j', CMD);
        e.base_layout = Some('c');
        assert_eq!(action(&mac, &e), None);
        // The AZERTY number row still goes to the tabs.
        let mut e = ch('&', CMD);
        e.base_layout = Some('1');
        assert_eq!(action(&mac, &e), Some(Action::GotoTab(1)));
        let mut e = ch('é', CMD);
        e.base_layout = Some('2');
        assert_eq!(action(&mac, &e), Some(Action::GotoTab(2)));
    }

    #[test]
    fn bind_overrides_and_unbind_passes_through() {
        let mut t = Keybindings::defaults(Platform::MacOs);
        t.bind(combo("cmd+d"), Action::SplitDown);
        assert_eq!(action(&t, &ch('d', CMD)), Some(Action::SplitDown));

        t.unbind(combo("cmd+k"));
        assert!(t.is_unbound(&combo("cmd+k")));
        assert_eq!(t.get(&combo("cmd+k")), None);
        assert_eq!(action(&t, &ch('k', CMD)), None);

        // Binding again replaces the unbinding.
        t.bind(combo("cmd+k"), Action::ClearScrollback);
        assert!(!t.is_unbound(&combo("cmd+k")));
        assert_eq!(action(&t, &ch('k', CMD)), Some(Action::ClearScrollback));
    }

    #[test]
    fn unbound_exact_combo_stops_lower_priority_matches() {
        let mut t = Keybindings::defaults(Platform::Linux);
        t.unbind(combo("ctrl+shift+equal"));
        let mut e = ch('=', CTRL | SHIFT);
        e.shifted = Some('+');
        assert_eq!(action(&t, &e), None);
    }

    #[test]
    fn combos_for_lists_every_binding_of_an_action() {
        let t = Keybindings::defaults(Platform::Linux);
        let combos: Vec<_> = t.combos_for(&Action::NextPane).collect();
        assert_eq!(combos.len(), 2);
        assert!(combos.contains(&combo("ctrl+shift+n")));
        assert!(combos.contains(&combo("ctrl+tab")));
    }

    #[test]
    fn format_combo_round_trips_and_uses_platform_names() {
        for platform in Platform::ALL {
            for b in default_bindings(platform) {
                let s = format_combo(&b.combo, platform);
                assert_eq!(combo(&s), b.combo, "{s}");
            }
        }
        assert_eq!(
            format_combo(&combo("shift+cmd+d"), Platform::MacOs),
            "cmd+shift+d"
        );
        assert_eq!(
            format_combo(&combo("ctrl+cmd+f"), Platform::MacOs),
            "cmd+ctrl+f"
        );
        assert_eq!(format_combo(&combo("super+d"), Platform::Linux), "super+d");
        assert_eq!(
            format_combo(&combo("ctrl+plus"), Platform::Linux),
            "ctrl+plus"
        );
        assert_eq!(format_combo(&combo("cmd+,"), Platform::MacOs), "cmd+,");
        assert_eq!(format_combo(&combo("cmd+["), Platform::MacOs), "cmd+[");
        assert_eq!(
            format_combo(&combo("ctrl+space"), Platform::Linux),
            "ctrl+space"
        );
        assert_eq!(
            format_combo(&combo("alt+pageup"), Platform::Linux),
            "alt+pageup"
        );
    }
}
