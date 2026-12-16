//! The keybinding editor's model: every action with the key combos bound
//! to it, the search over them, and recording a new combo with conflict
//! detection.

use meltty_config::{Action, Config, Keybindings, Platform, format_combo};
use meltty_input::{Key, KeyCombo, KeyEvent, KeyState, Modifiers, NamedKey};

use crate::tabs::title::shortcut_label;

/// One action in the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapRow {
    /// The action.
    pub action: Action,
    /// Its config name, with the argument (`goto_tab = 3`).
    pub name: String,
    /// What it does.
    pub description: &'static str,
    /// The combos bound to it now, in order.
    pub combos: Vec<KeyCombo>,
    /// The combos bound to it by default.
    pub defaults: Vec<KeyCombo>,
}

impl KeymapRow {
    /// Whether the bindings differ from the defaults.
    pub fn is_modified(&self) -> bool {
        self.combos != self.defaults
    }

    /// Whether every word of `query` is in the name, the description or
    /// a combo (as shown or as written in the file).
    pub fn matches(&self, query: &str, platform: Platform) -> bool {
        let labels: Vec<String> = self
            .combos
            .iter()
            .flat_map(|c| [shortcut_label(c, platform), format_combo(c, platform)])
            .collect();
        query.split_whitespace().all(|word| {
            let word = word.to_lowercase();
            let name = self.name.to_lowercase();
            name.contains(&word)
                || name.replace('_', " ").contains(&word)
                || self.description.to_lowercase().contains(&word)
                || labels.iter().any(|l| l.to_lowercase().contains(&word))
        })
    }
}

/// The defaults a config's keybindings start from.
pub fn default_table(config: &Config, platform: Platform) -> Keybindings {
    if config.keybindings_inherit_defaults {
        Keybindings::defaults(platform)
    } else {
        Keybindings::empty()
    }
}

/// Every action with its combos: the actions without an argument in
/// documentation order, then each `goto_tab` and `send_text` that is
/// bound (now or by default).
pub fn rows(config: &Config, platform: Platform) -> Vec<KeymapRow> {
    let defaults = default_table(config, platform);
    let row = |action: Action| {
        let combos = config.keybindings.combos_for(&action).collect();
        let default_combos = defaults.combos_for(&action).collect();
        KeymapRow {
            name: action.to_string(),
            description: action.description(),
            combos,
            defaults: default_combos,
            action,
        }
    };
    let mut out: Vec<KeymapRow> = Action::all_names()
        .filter_map(Action::from_name)
        .map(row)
        .collect();
    let mut with_args: Vec<Action> = config
        .keybindings
        .iter()
        .chain(defaults.iter())
        .map(|b| b.action.clone())
        .filter(|a| matches!(a, Action::GotoTab(_) | Action::SendText(_)))
        .collect();
    with_args.sort();
    with_args.dedup();
    out.extend(with_args.into_iter().map(row));
    out
}

/// A combo being recorded for an action or the global hotkey.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorder {
    /// The action it will be bound to; `None`: the global hotkey, which
    /// runs no action of meltty's and can be cleared.
    pub action: Option<Action>,
    /// The combo it replaces (editing a binding), if any.
    pub replacing: Option<KeyCombo>,
    /// The combo pressed so far.
    pub combo: Option<KeyCombo>,
    /// Backspace cleared the combo: Enter saves no hotkey.
    pub cleared: bool,
    /// Why the last key was not taken.
    pub refused: Option<&'static str>,
}

/// What a key did to a [`Recorder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKey {
    /// It is the combo now.
    Captured,
    /// Enter: save the combo.
    Save,
    /// Escape: stop without saving.
    Cancel,
    /// Not usable (shown in [`Recorder::refused`]) or a release.
    Ignored,
}

impl Recorder {
    /// Record a combo for `action`, replacing `replacing`.
    pub fn new(action: Action, replacing: Option<KeyCombo>) -> Recorder {
        Recorder {
            action: Some(action),
            replacing,
            combo: None,
            cleared: false,
            refused: None,
        }
    }

    /// Record the global hotkey.
    pub fn hotkey() -> Recorder {
        Recorder {
            action: None,
            ..Recorder::new(Action::Quit, None)
        }
    }

    /// Handle a key: plain Enter saves (once a combo was pressed, or the
    /// hotkey's was cleared), plain Escape cancels, plain Backspace
    /// clears; any other key with a modifier, and keys such as F1 or the
    /// arrows on their own, become the combo. Typing keys without a
    /// modifier are refused: bound, they could no longer be typed.
    pub fn key(&mut self, key: &KeyEvent) -> RecordKey {
        if key.state == KeyState::Release || is_modifier_key(key.key) {
            return RecordKey::Ignored;
        }
        let mods = key.mods.bindable();
        let plain = mods.is_empty();
        match key.key {
            Key::Named(NamedKey::Enter) if plain => {
                let clear = self.cleared && self.action.is_none();
                return if self.combo.is_some() || clear {
                    RecordKey::Save
                } else {
                    RecordKey::Ignored
                };
            }
            Key::Named(NamedKey::Escape) if plain => return RecordKey::Cancel,
            Key::Named(NamedKey::Backspace) if plain => {
                self.combo = None;
                self.cleared = true;
                self.refused = None;
                return RecordKey::Captured;
            }
            _ => {}
        }
        let combo = KeyCombo::new(key.key, mods);
        let typing = matches!(key.key, Key::Char(_)) || key.key == Key::Named(NamedKey::Tab);
        if typing && (mods - Modifiers::SHIFT).is_empty() {
            self.refused = Some("Add a modifier: a key alone types text");
            return RecordKey::Ignored;
        }
        self.combo = Some(combo);
        self.cleared = false;
        self.refused = None;
        RecordKey::Captured
    }

    /// The other action `keybindings` binds the recorded combo to: saving
    /// a binding takes the combo from it, saving the hotkey shadows it
    /// (a global hotkey takes its keys before any app sees them).
    pub fn conflict<'a>(&self, keybindings: &'a Keybindings) -> Option<&'a Action> {
        let combo = self.combo?;
        keybindings
            .get(&combo)
            .map(|b| &b.action)
            .filter(|a| Some(*a) != self.action.as_ref())
    }

    /// The line shown while recording: what the keys do, why a key was
    /// refused or what the combo is bound to now; with whether it is a
    /// warning.
    pub fn help(&self, keybindings: &Keybindings, platform: Platform) -> (String, bool) {
        if let Some(why) = self.refused {
            return (why.to_owned(), true);
        }
        if let (Some(other), Some(combo)) = (self.conflict(keybindings), self.combo) {
            let combo = shortcut_label(&combo, platform);
            let then = if self.action.is_some() {
                "Enter takes it"
            } else {
                "the hotkey takes it"
            };
            return (format!("{combo} is bound to {other} · {then}"), true);
        }
        let text = if self.action.is_some() {
            "Press the keys · Enter saves · Esc cancels"
        } else if self.cleared {
            "No hotkey · Enter saves · Esc cancels"
        } else {
            "Enter saves · Esc cancels · ⌫ clears"
        };
        (text.to_owned(), false)
    }
}

fn is_modifier_key(key: Key) -> bool {
    matches!(
        key,
        Key::Named(
            NamedKey::Shift
                | NamedKey::Control
                | NamedKey::Alt
                | NamedKey::Super
                | NamedKey::Hyper
                | NamedKey::Meta
                | NamedKey::IsoLevel3Shift
                | NamedKey::IsoLevel5Shift
                | NamedKey::CapsLock
                | NamedKey::NumLock
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(combo: &str) -> KeyEvent {
        let c: KeyCombo = combo.parse().unwrap();
        KeyEvent {
            key: c.key,
            mods: c.mods,
            ..KeyEvent::default()
        }
    }

    #[test]
    fn every_action_has_a_row() {
        let config = Config::default_for(Platform::MacOs);
        let rows = rows(&config, Platform::MacOs);
        for name in Action::all_names().filter_map(Action::from_name) {
            assert!(rows.iter().any(|r| r.action == name), "{name}");
        }
        // goto_tab rows for the default cmd+1 … cmd+9.
        let tab3 = rows
            .iter()
            .find(|r| r.action == Action::GotoTab(3))
            .unwrap();
        assert_eq!(tab3.name, "goto_tab = 3");
        assert_eq!(tab3.combos, ["cmd+3".parse::<KeyCombo>().unwrap()]);
        assert!(rows.iter().all(|r| !r.is_modified()));
    }

    #[test]
    fn modified_rows_and_search() {
        let mut config = Config::default_for(Platform::Linux);
        config
            .keybindings
            .bind("ctrl+shift+y".parse().unwrap(), Action::SplitDown);
        let rows = rows(&config, Platform::Linux);
        let split = rows.iter().find(|r| r.action == Action::SplitDown).unwrap();
        assert!(split.is_modified());
        assert!(split.matches("split down", Platform::Linux));
        assert!(split.matches("ctrl+shift+y", Platform::Linux));
        assert!(split.matches("Shift+Y", Platform::Linux));
        assert!(split.matches("below", Platform::Linux), "the description");
        assert!(!split.matches("split nothing", Platform::Linux));
    }

    #[test]
    fn without_inherited_defaults_nothing_is_default() {
        let mut config = Config::default_for(Platform::Linux);
        config.keybindings_inherit_defaults = false;
        config.keybindings = Keybindings::empty();
        let rows = rows(&config, Platform::Linux);
        assert!(
            rows.iter()
                .all(|r| r.combos.is_empty() && r.defaults.is_empty())
        );
        assert!(!rows.iter().any(|r| matches!(r.action, Action::GotoTab(_))));
    }

    #[test]
    fn recording_takes_combos_with_modifiers() {
        let mut r = Recorder::new(Action::NewTab, None);
        assert_eq!(
            r.key(&press("enter")),
            RecordKey::Ignored,
            "nothing to save yet"
        );
        assert_eq!(r.key(&press("x")), RecordKey::Ignored);
        assert!(r.refused.is_some());
        assert_eq!(r.key(&press("shift+x")), RecordKey::Ignored);
        assert_eq!(r.key(&press("cmd+shift+x")), RecordKey::Captured);
        assert_eq!(r.combo, Some("cmd+shift+x".parse().unwrap()));
        assert!(r.refused.is_none());
        assert_eq!(
            r.key(&press("f5")),
            RecordKey::Captured,
            "function keys alone"
        );
        assert_eq!(r.key(&press("ctrl+enter")), RecordKey::Captured);
        assert_eq!(r.key(&press("backspace")), RecordKey::Captured);
        assert_eq!(r.combo, None, "cleared");
        r.key(&press("alt+left"));
        let shift = KeyEvent {
            key: Key::Named(NamedKey::Shift),
            mods: Modifiers::SHIFT,
            ..KeyEvent::default()
        };
        assert_eq!(r.key(&shift), RecordKey::Ignored, "modifiers alone");
        assert_eq!(r.key(&press("enter")), RecordKey::Save);
        assert_eq!(r.key(&press("escape")), RecordKey::Cancel);
    }

    #[test]
    fn the_hotkey_can_be_cleared() {
        let mut r = Recorder::hotkey();
        assert_eq!(r.key(&press("enter")), RecordKey::Ignored, "not yet");
        r.key(&press("ctrl+grave"));
        assert_eq!(r.key(&press("backspace")), RecordKey::Captured);
        assert_eq!(r.key(&press("enter")), RecordKey::Save, "no hotkey");
        assert_eq!(r.combo, None);
        // Pressing a combo again takes back the clearing.
        r.key(&press("backspace"));
        r.key(&press("ctrl+f12"));
        assert!(!r.cleared);
        // A binding has nothing to save without a combo.
        let mut b = Recorder::new(Action::NewTab, None);
        b.key(&press("cmd+shift+x"));
        b.key(&press("backspace"));
        assert_eq!(b.key(&press("enter")), RecordKey::Ignored);
    }

    #[test]
    fn the_hotkey_conflicts_with_every_bound_action() {
        let table = Keybindings::defaults(Platform::MacOs);
        let mut r = Recorder::hotkey();
        r.key(&press("cmd+q"));
        assert_eq!(r.conflict(&table), Some(&Action::Quit));
        let (text, warning) = r.help(&table, Platform::MacOs);
        assert_eq!(text, "⌘Q is bound to quit · the hotkey takes it");
        assert!(warning);
        r.key(&press("cmd+ctrl+alt+shift+j"));
        assert_eq!(r.conflict(&table), None);
        assert_eq!(
            r.help(&table, Platform::MacOs),
            ("Enter saves · Esc cancels · ⌫ clears".to_owned(), false)
        );
        r.key(&press("backspace"));
        assert!(r.help(&table, Platform::MacOs).0.starts_with("No hotkey"));
        r.key(&press("j"));
        assert!(r.help(&table, Platform::MacOs).1, "refused");
    }

    #[test]
    fn conflicts_name_the_other_action() {
        let table = Keybindings::defaults(Platform::MacOs);
        let mut r = Recorder::new(Action::SplitRight, None);
        r.key(&press("cmd+t"));
        assert_eq!(r.conflict(&table), Some(&Action::NewTab));
        assert_eq!(
            r.help(&table, Platform::MacOs).0,
            "⌘T is bound to new_tab · Enter takes it"
        );
        r.key(&press("cmd+d"));
        assert_eq!(r.conflict(&table), None, "already this action's");
        r.key(&press("cmd+ctrl+alt+shift+j"));
        assert_eq!(r.conflict(&table), None);
    }
}
