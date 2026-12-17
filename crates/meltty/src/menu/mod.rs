//! Menus: one model for the context menu (`context.rs`), a tab's menu
//! (`tab.rs`), the macOS menu bar and the Linux menu button (`bar.rs`),
//! ADR 0008.
//!
//! A [`Menu`] is a list of [`Item`]s: entries that run something (an
//! action, with its title from the command palette and its keys from the
//! live keybindings, as chips; or a command of the context menu), a
//! disabled header line, separators and submenus. Entries can be checked
//! (Broadcast Input, Zoom Pane) or disabled. Whoever shows a menu only
//! looks at this model, so a menu is built and tested without a window.

use meltty_config::{Action, Keybindings, Platform};
use meltty_input::KeyCombo;

use crate::command_palette::{key_chips, shown_shortcut};

pub mod bar;
pub mod context;
pub mod drawn;
pub mod modes;
pub mod tab;

/// The longest title an item shows, in characters; longer ones end in
/// "…" (a header naming a long URL, a paste history entry).
pub const MAX_TITLE: usize = 60;

/// Items of the macOS application and window menus that AppKit carries
/// out itself (they have no action).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Standard {
    /// About meltty.
    About,
    /// The Services submenu.
    Services,
    /// Show All (unhide the other applications).
    ShowAll,
    /// Zoom the window (the green button).
    ZoomWindow,
    /// Bring All to Front.
    BringAllToFront,
}

impl Standard {
    /// The item's title.
    pub fn title(self) -> &'static str {
        match self {
            Standard::About => "About meltty",
            Standard::Services => "Services",
            Standard::ShowAll => "Show All",
            Standard::ZoomWindow => "Zoom",
            Standard::BringAllToFront => "Bring All to Front",
        }
    }
}

/// What choosing an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuCommand {
    /// Run a keybinding action, as its keys would.
    Action(Action),
    /// Turn off a mode a program left on (Terminal State ▸).
    Mode(modes::ModeToggle),
    /// Something about what the context menu was opened on.
    Context(context::ContextCommand),
    /// Open the settings window on its keybindings page (Help ▸
    /// Keyboard Shortcuts).
    KeyboardShortcuts,
    /// A macOS item AppKit carries out.
    Standard(Standard),
}

impl MenuCommand {
    /// Whether the command concerns the application rather than a pane,
    /// its tab or its window: it may still run when the pane a context
    /// menu was opened on is gone (a native menu stays open while its
    /// pane's program exits).
    pub fn is_app_level(&self) -> bool {
        match self {
            MenuCommand::Action(action) => is_app_action(action),
            MenuCommand::KeyboardShortcuts | MenuCommand::Standard(_) => true,
            MenuCommand::Mode(_) | MenuCommand::Context(_) => false,
        }
    }
}

/// Whether `action` is the application's own, which does the same
/// whatever window or pane is in front (or none).
pub fn is_app_action(action: &Action) -> bool {
    matches!(
        action,
        Action::Quit
            | Action::Hide
            | Action::HideOthers
            | Action::OpenSettings
            | Action::OpenConfigFile
            | Action::ReloadConfig
            | Action::ToggleSecureInput
            | Action::NewWindow
    )
}

/// An item chosen in a native menu (macOS), on its way to the event
/// loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuChoice {
    /// In the context menu opened on `pane` of `window`.
    Context {
        /// The window it was opened in.
        window: winit::window::WindowId,
        /// The pane it is about.
        pane: crate::pane::PaneId,
        /// What was chosen.
        command: MenuCommand,
    },
    /// In the menu bar: for the window in front.
    Bar(MenuCommand),
}

/// An item that runs something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The title.
    pub title: String,
    /// The keys that run it, one chip each (`⇧`, `⌘`, `D`), or none.
    pub keys: Vec<String>,
    /// The combo the chips show, for a native menu's key equivalent.
    pub combo: Option<KeyCombo>,
    /// `Some` for an item with a check mark: whether it is checked.
    pub checked: Option<bool>,
    /// Whether it can be chosen.
    pub enabled: bool,
    /// What it does.
    pub command: MenuCommand,
}

impl Entry {
    /// An entry titled `title` that runs `command`, without keys.
    pub fn new(title: impl Into<String>, command: MenuCommand) -> Entry {
        Entry {
            title: shorten(&title.into(), MAX_TITLE),
            keys: Vec::new(),
            combo: None,
            checked: None,
            enabled: true,
            command,
        }
    }

    /// With a check mark, checked or not.
    pub fn checked(mut self, on: bool) -> Entry {
        self.checked = Some(on);
        self
    }

    /// Enabled or not.
    pub fn enabled(mut self, enabled: bool) -> Entry {
        self.enabled = enabled;
        self
    }
}

/// Why a submenu is special to the system (macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// The application menu, named after the app.
    App,
    /// The Window menu, where macOS lists the windows.
    Window,
    /// The Help menu, where macOS adds its search field.
    Help,
}

/// A submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submenu {
    /// Its title in the parent menu.
    pub title: String,
    /// Its items.
    pub menu: Menu,
    /// What the system makes of it, if anything.
    pub role: Option<Role>,
}

/// An item of a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// Runs something.
    Entry(Entry),
    /// Opens another menu.
    Submenu(Submenu),
    /// A line saying what the menu is about; never chosen.
    Header(String),
    /// A line between groups of items.
    Separator,
}

impl Item {
    /// The title shown, if the item has one.
    pub fn title(&self) -> Option<&str> {
        match self {
            Item::Entry(entry) => Some(&entry.title),
            Item::Submenu(submenu) => Some(&submenu.title),
            Item::Header(text) => Some(text),
            Item::Separator => None,
        }
    }

    /// Whether the item can be chosen or opened.
    pub fn is_enabled(&self) -> bool {
        match self {
            Item::Entry(entry) => entry.enabled,
            Item::Submenu(submenu) => !submenu.menu.is_empty(),
            Item::Header(_) | Item::Separator => false,
        }
    }
}

/// A menu: items, with separators only between groups.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Menu {
    /// The items, top to bottom.
    pub items: Vec<Item>,
}

impl Menu {
    /// An empty menu.
    pub fn new() -> Menu {
        Menu::default()
    }

    /// Whether the menu has no items.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Add a group of items, after a separator if items come before it.
    /// An empty group adds nothing.
    pub fn section(&mut self, items: impl IntoIterator<Item = Item>) {
        let mut items = items.into_iter().peekable();
        if items.peek().is_none() {
            return;
        }
        if !self.items.is_empty() && self.items.last() != Some(&Item::Separator) {
            self.items.push(Item::Separator);
        }
        self.items.extend(items);
    }

    /// Add one item.
    pub fn push(&mut self, item: Item) {
        self.items.push(item);
    }

    /// Every entry, in submenus too, depth first.
    pub fn entries(&self) -> Vec<&Entry> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a Entry>) {
        for item in &self.items {
            match item {
                Item::Entry(entry) => out.push(entry),
                Item::Submenu(submenu) => submenu.menu.collect(out),
                Item::Header(_) | Item::Separator => {}
            }
        }
    }

    /// The item at `path`: an index in this menu, then in the submenu
    /// there, and so on.
    pub fn item(&self, path: &[usize]) -> Option<&Item> {
        let (&first, rest) = path.split_first()?;
        let item = self.items.get(first)?;
        match (item, rest.is_empty()) {
            (_, true) => Some(item),
            (Item::Submenu(submenu), false) => submenu.menu.item(rest),
            _ => None,
        }
    }

    /// The entry at `path`: the titles of the submenus down to it, then
    /// its own.
    pub fn find_entry(&self, path: &[&str]) -> Option<&Entry> {
        let (first, rest) = path.split_first()?;
        self.items
            .iter()
            .find_map(|item| match (item, rest.is_empty()) {
                (Item::Entry(entry), true) if entry.title == *first => Some(entry),
                (Item::Submenu(submenu), false) if submenu.title == *first => {
                    submenu.menu.find_entry(rest)
                }
                _ => None,
            })
    }

    /// The submenu at `path` (empty: this menu).
    pub fn submenu(&self, path: &[usize]) -> Option<&Menu> {
        if path.is_empty() {
            return Some(self);
        }
        match self.item(path)? {
            Item::Submenu(submenu) => Some(&submenu.menu),
            _ => None,
        }
    }

    /// The titles of the items, `---` for separators and `[header]` for
    /// headers, submenus followed by ` ▸` (for tests and logs).
    pub fn outline(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|item| match item {
                Item::Entry(entry) => {
                    let mark = match entry.checked {
                        Some(true) => "✓ ",
                        _ => "",
                    };
                    format!("{mark}{}", entry.title)
                }
                Item::Submenu(submenu) => format!("{} ▸", submenu.title),
                Item::Header(text) => format!("[{text}]"),
                Item::Separator => "---".to_owned(),
            })
            .collect()
    }
}

/// Builds entries for actions: their titles and the keys bound to them
/// on a platform.
#[derive(Debug, Clone, Copy)]
pub struct Keys<'a> {
    /// The keybinding table in effect.
    pub keybindings: &'a Keybindings,
    /// Whose key names and conventions.
    pub platform: Platform,
}

impl Keys<'_> {
    /// An entry running `action`, titled as in menus, with the keys the
    /// command palette shows for it.
    pub fn entry(&self, action: Action) -> Entry {
        let entry = Entry {
            title: menu_title(&action).to_owned(),
            keys: Vec::new(),
            combo: None,
            checked: None,
            enabled: true,
            command: MenuCommand::Action(action.clone()),
        };
        self.with_keys_of(entry, &action)
    }

    /// `entry` with the keys bound to `action` as its chips: an item
    /// that does what `action` does (Find in All Panes with the
    /// selection as its query) shows how to do it without the menu.
    pub fn with_keys_of(&self, mut entry: Entry, action: &Action) -> Entry {
        let combo = shown_shortcut(self.keybindings, action, self.platform);
        entry.keys = combo
            .map(|c| key_chips(&c, self.platform))
            .unwrap_or_default();
        entry.combo = combo;
        entry
    }

    /// [`Keys::entry`] as an item.
    pub fn item(&self, action: Action) -> Item {
        Item::Entry(self.entry(action))
    }
}

/// The title of `action` in a menu: the command palette's, without
/// "Toggle" (the check mark shows whether it is on), with "…" for those
/// that open a window or ask something first, and shorter where macOS
/// menus have a usual name.
pub fn menu_title(action: &Action) -> &'static str {
    match action {
        Action::OpenSettings => "Settings…",
        Action::CommandPalette => "Command Palette",
        Action::PasswordManager => "Password Manager…",
        Action::RenameTab => "Rename Tab…",
        Action::RenamePane => "Rename Pane…",
        Action::Find => "Find…",
        Action::FindInAllPanes => "Find in All Panes…",
        Action::ToggleZoom => "Zoom Pane",
        Action::Minimize => "Minimize",
        Action::HideOthers => "Hide Others",
        other => {
            let title = other.title();
            title.strip_prefix("Toggle ").unwrap_or(title)
        }
    }
}

/// `text` on one line, at most `max` characters: control characters
/// become spaces, runs of blanks one space, and a longer text ends in
/// "…".
pub fn shorten(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            count += 1;
            space = false;
        }
        out.push(c);
        count += 1;
        if count > max {
            while count >= max {
                out.pop();
                count -= 1;
            }
            out.truncate(out.trim_end().len());
            out.push('…');
            return out;
        }
    }
    out
}

/// `text` shortened in the middle to at most `max` characters, keeping
/// its start and end ("https://exa…/page.html"): for URLs and paths,
/// whose ends say most.
pub fn shorten_middle(text: &str, max: usize) -> String {
    // Paths and URLs from the terminal are capped well below this.
    let one_line = shorten(text, 4 * MAX_TITLE + max);
    let chars: Vec<char> = one_line.chars().collect();
    if chars.len() <= max || max < 3 {
        return shorten(text, max);
    }
    let keep = max - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_are_separated_once() {
        let mut menu = Menu::new();
        menu.section([]);
        menu.section([Item::Header("x".into())]);
        menu.section(Vec::new());
        menu.section([
            Item::Entry(Entry::new("a", MenuCommand::KeyboardShortcuts)),
            Item::Entry(Entry::new("b", MenuCommand::KeyboardShortcuts)),
        ]);
        menu.section([Item::Entry(Entry::new("c", MenuCommand::KeyboardShortcuts))]);
        assert_eq!(menu.outline(), ["[x]", "---", "a", "b", "---", "c"]);
    }

    #[test]
    fn items_by_path() {
        let mut inner = Menu::new();
        inner.push(Item::Entry(Entry::new(
            "deep",
            MenuCommand::KeyboardShortcuts,
        )));
        let mut menu = Menu::new();
        menu.push(Item::Separator);
        menu.push(Item::Submenu(Submenu {
            title: "More".into(),
            menu: inner,
            role: None,
        }));
        assert_eq!(menu.item(&[1, 0]).and_then(Item::title), Some("deep"));
        assert_eq!(menu.item(&[0, 0]), None, "a separator has no items");
        assert_eq!(menu.item(&[]), None);
        assert_eq!(menu.submenu(&[1]).map(|m| m.items.len()), Some(1));
        assert_eq!(menu.submenu(&[]), Some(&menu));
        assert_eq!(menu.entries().len(), 1);
        assert!(menu.items[1].is_enabled());
        assert!(!menu.items[0].is_enabled());
    }

    #[test]
    fn action_entries_have_the_palette_titles_and_keys() {
        let table = Keybindings::defaults(Platform::MacOs);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::MacOs,
        };
        let split = keys.entry(Action::SplitRight);
        assert_eq!(split.title, "Split Pane Right");
        assert_eq!(split.keys, ["⌘", "D"]);
        assert_eq!(split.combo, "cmd+d".parse().ok());
        assert_eq!(split.command, MenuCommand::Action(Action::SplitRight));
        assert_eq!(keys.entry(Action::ToggleZoom).title, "Zoom Pane");
        assert_eq!(
            keys.entry(Action::ToggleBroadcastInput).title,
            "Broadcast Input"
        );
        assert_eq!(keys.entry(Action::OpenSettings).title, "Settings…");
        assert_eq!(keys.entry(Action::OpenSettings).keys, ["⌘", ","]);
        // It asks for the name first, as Rename Tab… does.
        assert_eq!(keys.entry(Action::RenamePane).title, "Rename Pane…");
        // Nothing bound: no chips.
        assert!(keys.entry(Action::EqualizePanes).keys.is_empty());
        let linux = Keybindings::defaults(Platform::Linux);
        let keys = Keys {
            keybindings: &linux,
            platform: Platform::Linux,
        };
        assert_eq!(keys.entry(Action::SplitRight).keys, ["Ctrl", "Shift", "E"]);
    }

    #[test]
    fn only_application_commands_outlive_their_pane() {
        use context::ContextCommand as C;
        for action in [Action::Quit, Action::NewWindow, Action::OpenSettings] {
            assert!(MenuCommand::Action(action).is_app_level());
        }
        assert!(MenuCommand::KeyboardShortcuts.is_app_level());
        assert!(MenuCommand::Standard(Standard::About).is_app_level());
        for action in [
            Action::ClosePane,
            Action::Paste,
            Action::ResetAndClear,
            Action::NewTab,
            Action::CloseWindow,
            Action::SplitRight,
        ] {
            assert!(
                !MenuCommand::Action(action.clone()).is_app_level(),
                "{action}"
            );
        }
        let mode = MenuCommand::Mode(modes::ModeToggle::BracketedPaste);
        assert!(!mode.is_app_level());
        let paste = MenuCommand::Context(C::Paste("ls\n".into()));
        assert!(!paste.is_app_level(), "a history entry goes to its pane");
    }

    #[test]
    fn titles_are_shortened_to_one_line() {
        assert_eq!(shorten("  a\tb\n\nc  ", 10), "a b c");
        assert_eq!(shorten("abcdef", 6), "abcdef");
        assert_eq!(shorten("abcdefg", 6), "abcde…");
        assert_eq!(shorten("\x1b[31mred", 20), "[31mred");
        assert_eq!(shorten("", 5), "");
        assert_eq!(
            shorten_middle("https://example.com/a/very/long/path/page.html", 20),
            "https://ex…page.html"
        );
        assert_eq!(shorten_middle("short", 20), "short");
        assert_eq!(shorten_middle("abcdef", 2), "a…");
        assert!(shorten(&"x".repeat(10_000), MAX_TITLE).chars().count() <= MAX_TITLE);
    }
}
