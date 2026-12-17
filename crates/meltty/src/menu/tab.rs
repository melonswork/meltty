//! The menu of a tab: a right click on it in the tab bar or the title
//! row opens it, on the tab it makes the current one (ADR 0008). Its
//! items are actions on the current tab, so the same ones as in the
//! Window and Shell menus, with their keys.

use meltty_config::Action;

use super::{Item, Keys, MAX_TITLE, Menu, Submenu, shorten};

/// What the tab menu needs.
#[derive(Debug, Clone)]
pub struct TabEnv<'a> {
    /// Keys and their platform.
    pub keys: Keys<'a>,
    /// The tab's title, as the tab shows it.
    pub title: &'a str,
    /// Its place in the tab bar, from 0.
    pub index: usize,
    /// Tabs in the window.
    pub tabs: usize,
    /// The menus of the menu bar where nothing else opens them (see
    /// [`super::context::Env::menus`]): the menu ends with them.
    pub menus: Option<Menu>,
}

/// The menu of the tab `env` is about: its title, New Tab, Rename Tab…,
/// moving it (left and right as far as it can go, into a window of its
/// own when others stay), closing it or the others, then Menus ▸ where
/// nothing else opens them.
pub fn tab_menu(env: &TabEnv<'_>) -> Menu {
    let keys = &env.keys;
    let others = env.tabs > 1;
    let mut menu = Menu::new();
    menu.section([Item::Header(shorten(env.title, MAX_TITLE))]);
    menu.section([keys.item(Action::NewTab)]);
    menu.section([keys.item(Action::RenameTab)]);
    let mut moves = Vec::new();
    if env.index > 0 {
        moves.push(keys.item(Action::MoveTabLeft));
    }
    if env.index + 1 < env.tabs {
        moves.push(keys.item(Action::MoveTabRight));
    }
    if others {
        moves.push(keys.item(Action::MoveTabToNewWindow));
    }
    menu.section(moves);
    let mut close = vec![keys.item(Action::CloseTab)];
    if others {
        close.push(keys.item(Action::CloseOtherTabs));
    }
    menu.section(close);
    if let Some(menus) = &env.menus {
        menu.section([Item::Submenu(Submenu {
            title: "Menus".into(),
            menu: menus.clone(),
            role: None,
        })]);
    }
    menu
}

#[cfg(test)]
mod tests {
    use meltty_config::{Keybindings, Platform};

    use super::*;
    use crate::menu::MenuCommand;

    fn env<'a>(table: &'a Keybindings, index: usize, tabs: usize) -> TabEnv<'a> {
        TabEnv {
            keys: Keys {
                keybindings: table,
                platform: Platform::MacOs,
            },
            title: "vim\tnotes.md",
            index,
            tabs,
            menus: None,
        }
    }

    #[test]
    fn a_middle_tab_can_go_either_way() {
        let table = Keybindings::defaults(Platform::MacOs);
        let menu = tab_menu(&env(&table, 1, 3));
        assert_eq!(
            menu.outline(),
            [
                "[vim notes.md]",
                "---",
                "New Tab",
                "---",
                "Rename Tab…",
                "---",
                "Move Tab Left",
                "Move Tab Right",
                "Move Tab to New Window",
                "---",
                "Close Tab",
                "Close Other Tabs",
            ]
        );
        let entries = menu.entries();
        assert_eq!(entries[0].keys, ["⌘", "T"], "key chips");
        assert_eq!(
            entries.last().map(|e| &e.command),
            Some(&MenuCommand::Action(Action::CloseOtherTabs))
        );
    }

    #[test]
    fn the_ends_and_a_lone_tab_leave_out_what_cannot_be() {
        let table = Keybindings::defaults(Platform::MacOs);
        let first = tab_menu(&env(&table, 0, 2)).outline();
        assert!(!first.contains(&"Move Tab Left".to_owned()));
        assert!(first.contains(&"Move Tab Right".to_owned()));
        let last = tab_menu(&env(&table, 1, 2)).outline();
        assert!(last.contains(&"Move Tab Left".to_owned()));
        assert!(!last.contains(&"Move Tab Right".to_owned()));
        // A window's only tab stays where it is, with no others to close.
        assert_eq!(
            tab_menu(&env(&table, 0, 1)).outline(),
            [
                "[vim notes.md]",
                "---",
                "New Tab",
                "---",
                "Rename Tab…",
                "---",
                "Close Tab",
            ]
        );
    }

    #[test]
    fn without_a_menu_button_the_menus_come_last() {
        let table = Keybindings::defaults(Platform::Linux);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::Linux,
        };
        let bar = crate::menu::bar::linux_menu(&keys, &crate::menu::bar::BarState::default());
        let mut env = env(&table, 0, 2);
        env.keys = keys;
        env.menus = Some(bar.clone());
        let menu = tab_menu(&env);
        let outline = menu.outline();
        assert_eq!(outline[outline.len() - 2..], ["---", "Menus ▸"]);
        let menus = menu.submenu(&[menu.items.len() - 1]).unwrap();
        assert_eq!(menus.outline(), bar.outline());
    }
}
