//! Terminal State ▸: the modes a program turned on in a pane, as items
//! that turn them off again. A program that crashed (or was killed)
//! leaves its modes on: the mouse keeps sending reports, keys come out
//! as escape codes, pastes are wrapped in brackets. Unchecking an item
//! turns its mode off, as the program should have; Reset Terminal and
//! Reset and Clear follow for the rest.
//!
//! The modes are switched off by feeding the terminal the sequences a
//! program would send ([`ModeToggle::off_sequence`]), so the terminal
//! reports the change to the window as it does for a program's.

use meltty_config::Action;
use meltty_input::{KeyboardModes, KittyKeyboardFlags, MouseEncoding, MouseModes, MouseProtocol};
use meltty_term::TermModes;

use super::{Entry, Item, Keys, Menu, MenuCommand};

/// A mode Terminal State can turn off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModeToggle {
    /// Mouse reporting (modes 9, 1000, 1002, 1003 and their encodings).
    MouseReporting,
    /// Focus reporting (mode 1004).
    FocusReporting,
    /// Bracketed paste (mode 2004).
    BracketedPaste,
    /// Application cursor keys (DECCKM, mode 1).
    ApplicationCursor,
    /// Application keypad (DECKPAM).
    ApplicationKeypad,
    /// xterm's modifyOtherKeys (`CSI > 4 ; n m`).
    ModifyOtherKeys,
    /// The kitty keyboard protocol: every entry of its flag stack.
    KittyKeyboard,
}

impl ModeToggle {
    /// What a program sends to turn the mode off.
    pub fn off_sequence(self) -> &'static [u8] {
        match self {
            ModeToggle::MouseReporting => {
                b"\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l"
            }
            ModeToggle::FocusReporting => b"\x1b[?1004l",
            ModeToggle::BracketedPaste => b"\x1b[?2004l",
            ModeToggle::ApplicationCursor => b"\x1b[?1l",
            ModeToggle::ApplicationKeypad => b"\x1b>",
            ModeToggle::ModifyOtherKeys => b"\x1b[>4m",
            // Pops more entries than the stack holds, then clears what a
            // `CSI = flags u` set without a push.
            ModeToggle::KittyKeyboard => b"\x1b[<99u\x1b[=0;1u\x1b[<99u",
        }
    }
}

/// The modes of a pane that Terminal State shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TermState {
    /// The terminal's modes.
    pub modes: TermModes,
    /// Its keyboard modes.
    pub keyboard: KeyboardModes,
    /// Its mouse modes.
    pub mouse: MouseModes,
    /// The alternate screen is shown.
    pub alt_screen: bool,
}

impl TermState {
    /// The state of `term`.
    pub fn of(term: &meltty_term::Terminal) -> TermState {
        TermState {
            modes: term.modes(),
            keyboard: term.keyboard_modes(),
            mouse: term.mouse_modes(),
            alt_screen: term.is_alt_screen(),
        }
    }
}

/// How the mouse is reported, for the item: "Mouse Reporting (1002,
/// SGR)".
fn mouse_title(mouse: &MouseModes) -> Option<String> {
    let protocol = match mouse.protocol {
        MouseProtocol::Off => return None,
        MouseProtocol::X10 => "9",
        MouseProtocol::Normal => "1000",
        MouseProtocol::ButtonEvent => "1002",
        MouseProtocol::AnyEvent => "1003",
    };
    let encoding = match mouse.encoding {
        MouseEncoding::Default => "X10",
        MouseEncoding::Utf8 => "UTF-8",
        MouseEncoding::Sgr => "SGR",
        MouseEncoding::Urxvt => "urxvt",
        MouseEncoding::SgrPixels => "SGR pixels",
    };
    Some(format!("Mouse Reporting ({protocol}, {encoding})"))
}

/// The kitty keyboard flags as the protocol numbers them: "1+2+8".
fn kitty_title(flags: KittyKeyboardFlags) -> Option<String> {
    if flags.is_empty() {
        return None;
    }
    let bits: Vec<String> = flags.iter().map(|f| f.bits().to_string()).collect();
    Some(format!("kitty Keyboard Protocol ({})", bits.join("+")))
}

/// Terminal State ▸ for `state`: each mode that is on, checked (choosing
/// it turns it off), the alternate screen as a line that cannot be
/// chosen, then Reset Terminal and Reset and Clear with the keys `keys`
/// binds to them.
pub fn terminal_state_menu(state: &TermState, keys: &Keys<'_>) -> Menu {
    let toggle =
        |title: String, mode| Item::Entry(Entry::new(title, MenuCommand::Mode(mode)).checked(true));
    let mut on = Vec::new();
    if let Some(title) = mouse_title(&state.mouse) {
        on.push(toggle(title, ModeToggle::MouseReporting));
    }
    if state.modes.contains(TermModes::FOCUS_REPORTING) {
        on.push(toggle("Focus Reporting".into(), ModeToggle::FocusReporting));
    }
    if state.modes.contains(TermModes::BRACKETED_PASTE) {
        on.push(toggle("Bracketed Paste".into(), ModeToggle::BracketedPaste));
    }
    if state.keyboard.app_cursor {
        on.push(toggle(
            "Application Cursor Keys".into(),
            ModeToggle::ApplicationCursor,
        ));
    }
    if state.keyboard.app_keypad {
        on.push(toggle(
            "Application Keypad".into(),
            ModeToggle::ApplicationKeypad,
        ));
    }
    if state.keyboard.modify_other_keys > 0 {
        on.push(toggle(
            format!("modifyOtherKeys {}", state.keyboard.modify_other_keys),
            ModeToggle::ModifyOtherKeys,
        ));
    }
    if let Some(title) = kitty_title(state.keyboard.kitty) {
        on.push(toggle(title, ModeToggle::KittyKeyboard));
    }
    if state.alt_screen {
        // Leaving it is the program's: it would lose what it shows.
        on.push(Item::Entry(
            Entry::new(
                "Alternate Screen",
                MenuCommand::Action(Action::ResetTerminal),
            )
            .checked(true)
            .enabled(false),
        ));
    }
    let mut menu = Menu::new();
    if on.is_empty() {
        menu.push(Item::Header("No modes on".into()));
    }
    menu.section(on);
    menu.section([
        keys.item(Action::ResetTerminal),
        keys.item(Action::ResetAndClear),
    ]);
    menu
}

#[cfg(test)]
mod tests {
    use meltty_config::{Keybindings, Platform};
    use meltty_term::{TermConfig, TermSize, Terminal};

    use super::*;

    fn menu(state: &TermState) -> Menu {
        let table = Keybindings::defaults(Platform::Linux);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::Linux,
        };
        terminal_state_menu(state, &keys)
    }

    fn term(input: &[u8]) -> Terminal {
        let mut term = Terminal::new(TermSize::new(20, 5), TermConfig::default());
        term.advance(input);
        term
    }

    #[test]
    fn a_fresh_terminal_has_no_modes_on() {
        let menu = menu(&TermState::of(&term(b"")));
        assert_eq!(
            menu.outline(),
            [
                "[No modes on]",
                "---",
                "Reset Terminal",
                "Reset and Clear Terminal"
            ]
        );
        // With their keys, as everywhere else.
        let entries = menu.entries();
        assert_eq!(entries[0].keys, ["Ctrl", "Shift", "R"]);
        assert_eq!(entries[1].keys, ["Ctrl", "Shift", "G"]);
    }

    #[test]
    fn modes_a_program_left_on_are_listed() {
        let t = term(
            b"\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[?2004h\x1b[?1h\x1b=\x1b[>4;2m\x1b[?1049h\x1b[>1u",
        );
        let menu = menu(&TermState::of(&t));
        assert_eq!(
            menu.outline(),
            [
                "✓ Mouse Reporting (1002, SGR)",
                "✓ Focus Reporting",
                "✓ Bracketed Paste",
                "✓ Application Cursor Keys",
                "✓ Application Keypad",
                "✓ modifyOtherKeys 2",
                "✓ kitty Keyboard Protocol (1)",
                "✓ Alternate Screen",
                "---",
                "Reset Terminal",
                "Reset and Clear Terminal",
            ]
        );
        let alt = &menu.entries()[7];
        assert!(!alt.enabled);
    }

    #[test]
    fn unchecking_turns_each_mode_off() {
        let all =
            b"\x1b[?1003h\x1b[?1016h\x1b[?1004h\x1b[?2004h\x1b[?1h\x1b=\x1b[>4;1m\x1b[>3u\x1b[>31u";
        for toggle in [
            ModeToggle::MouseReporting,
            ModeToggle::FocusReporting,
            ModeToggle::BracketedPaste,
            ModeToggle::ApplicationCursor,
            ModeToggle::ApplicationKeypad,
            ModeToggle::ModifyOtherKeys,
            ModeToggle::KittyKeyboard,
        ] {
            let mut t = term(all);
            let before = menu(&TermState::of(&t)).entries().len();
            t.advance(toggle.off_sequence());
            let state = TermState::of(&t);
            let after = menu(&state);
            assert_eq!(after.entries().len(), before - 1, "{toggle:?}");
            assert!(
                !after
                    .entries()
                    .iter()
                    .any(|e| e.command == MenuCommand::Mode(toggle)),
                "{toggle:?} still listed"
            );
            match toggle {
                ModeToggle::MouseReporting => {
                    assert_eq!(state.mouse.protocol, MouseProtocol::Off);
                    assert_eq!(state.mouse.encoding, MouseEncoding::Default);
                }
                ModeToggle::KittyKeyboard => assert!(state.keyboard.kitty.is_empty()),
                _ => {}
            }
        }
        // `CSI = flags u` without a push sets the flags too.
        let mut t = term(b"\x1b[=5;1u");
        assert!(!t.keyboard_modes().kitty.is_empty());
        t.advance(ModeToggle::KittyKeyboard.off_sequence());
        assert!(t.keyboard_modes().kitty.is_empty());
    }

    #[test]
    fn titles_name_the_protocol_and_flags() {
        let mouse = MouseModes {
            protocol: MouseProtocol::AnyEvent,
            encoding: MouseEncoding::SgrPixels,
            alternate_scroll: false,
        };
        assert_eq!(
            mouse_title(&mouse).as_deref(),
            Some("Mouse Reporting (1003, SGR pixels)")
        );
        assert_eq!(mouse_title(&MouseModes::default()), None);
        let flags = KittyKeyboardFlags::DISAMBIGUATE_ESCAPE_CODES
            | KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES;
        assert_eq!(
            kitty_title(flags).as_deref(),
            Some("kitty Keyboard Protocol (1+8)")
        );
    }
}
