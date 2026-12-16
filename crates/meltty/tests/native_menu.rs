//! The native menus (macOS) built from the menu model. The context
//! menu: titles, headers, separators, submenus, check marks, disabled
//! items, the keys shown, and items that never act on those keys. The
//! menu bar: the model's menus and items, the system's Window, Help and
//! Services menus, live keys and states, and items chosen reaching the
//! event loop.
//!
//! AppKit's menus belong to the main thread, so this test has its own
//! `main` (no test harness) and runs there. On Linux there is nothing to
//! test: meltty draws its menus (see `render_menu.rs`).

#[cfg(target_os = "macos")]
fn main() {
    let mtm = objc2::MainThreadMarker::new().expect("runs on the main thread");
    context_menu(mtm);
    menu_bar(mtm);
    println!("native_menu: ok");
}

#[cfg(target_os = "macos")]
fn context_menu(mtm: objc2::MainThreadMarker) {
    use meltty_app::menu::modes::ModeToggle;
    use meltty_app::menu::{Entry, Item, Menu, MenuCommand, Submenu};
    use meltty_config::Action;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSEventType,
        NSMenu,
    };
    use objc2_foundation::{NSPoint, NSString};

    let entry = |title: &str, action: Action, combo: Option<&str>| {
        let mut entry = Entry::new(title, MenuCommand::Action(action));
        entry.combo = combo.map(|c| c.parse().unwrap());
        entry
    };
    let mut state = Menu::new();
    state.push(Item::Entry(
        Entry::new(
            "Bracketed Paste",
            MenuCommand::Mode(ModeToggle::BracketedPaste),
        )
        .checked(true),
    ));
    let mut menu = Menu::new();
    menu.section([Item::Header("https://example.com/".into())]);
    menu.section([
        Item::Entry(entry("Copy", Action::Copy, Some("cmd+c"))),
        Item::Entry(entry("Paste", Action::Paste, Some("cmd+v")).enabled(false)),
    ]);
    menu.section([
        Item::Entry(entry("Zoom Pane", Action::ToggleZoom, Some("cmd+shift+enter")).checked(false)),
        Item::Submenu(Submenu {
            title: "Terminal State".into(),
            menu: state,
            role: None,
        }),
    ]);

    let (ns, commands) = meltty_app::platform::macos_menu::build_context_menu(mtm, &menu);
    let items: Vec<_> = ns.itemArray().iter().collect();
    let titles: Vec<String> = items.iter().map(|i| i.title().to_string()).collect();
    assert_eq!(
        titles,
        [
            "https://example.com/",
            "",
            "Copy",
            "Paste",
            "",
            "Zoom Pane",
            "Terminal State"
        ]
    );
    // A section header from macOS 14 on, a plain item before.
    assert!(!items[0].isEnabled(), "a disabled header");
    assert!(items[0].action().is_none(), "that runs nothing");
    assert!(items[1].isSeparatorItem() && items[4].isSeparatorItem());
    // Keys shown as key equivalents, items tagged with their commands.
    let copy = &items[2];
    assert_eq!(copy.keyEquivalent().to_string(), "c");
    assert_eq!(
        copy.keyEquivalentModifierMask(),
        NSEventModifierFlags::Command
    );
    assert!(copy.isEnabled());
    assert_eq!(
        commands(copy.tag()),
        Some(MenuCommand::Action(Action::Copy))
    );
    assert!(!items[3].isEnabled(), "Paste is disabled");
    let zoom = &items[5];
    assert_eq!(zoom.keyEquivalent().to_string(), "\r");
    assert_eq!(
        zoom.keyEquivalentModifierMask(),
        NSEventModifierFlags::Command | NSEventModifierFlags::Shift
    );
    assert_eq!(zoom.state(), NSControlStateValueOff);
    assert_eq!(
        commands(zoom.tag()),
        Some(MenuCommand::Action(Action::ToggleZoom))
    );
    let submenu = items[6].submenu().expect("a submenu");
    let paste_mode = submenu.itemArray().iter().next().unwrap();
    assert_eq!(paste_mode.title().to_string(), "Bracketed Paste");
    assert_eq!(paste_mode.state(), NSControlStateValueOn);
    assert_eq!(
        commands(paste_mode.tag()),
        Some(MenuCommand::Mode(ModeToggle::BracketedPaste))
    );

    // Cmd+C is shown on Copy but goes to the keybinding table, not to
    // the item.
    // SAFETY: AppKit's key event constructor with plain arguments (no
    // graphics context, as documented).
    let event: Option<Retained<NSEvent>> = unsafe {
        objc2::msg_send![
            objc2::class!(NSEvent),
            keyEventWithType: NSEventType::KeyDown,
            location: NSPoint::new(0.0, 0.0),
            modifierFlags: NSEventModifierFlags::Command,
            timestamp: 0.0f64,
            windowNumber: 0isize,
            context: None::<&AnyObject>,
            characters: &*NSString::from_str("c"),
            charactersIgnoringModifiers: &*NSString::from_str("c"),
            isARepeat: false,
            keyCode: 8u16
        ]
    };
    let event = event.expect("a key event");
    let menu_ref: &NSMenu = &ns;
    assert!(!menu_ref.performKeyEquivalent(&event), "keys do not act");
}

/// The titles of `ns`'s first items next to the model's (AppKit may add
/// items of its own after them), submenus compared all the way down.
#[cfg(target_os = "macos")]
fn assert_same(ns: &objc2_app_kit::NSMenu, model: &meltty_app::menu::Menu, path: &str) {
    use meltty_app::menu::{Item, MenuCommand, Standard};

    // As AppKit does when the menu opens: the delegate brings it up to
    // date.
    if let Some(delegate) = ns.delegate() {
        use objc2_app_kit::NSMenuDelegate;
        delegate.menuNeedsUpdate(ns);
    }
    let items: Vec<_> = ns.itemArray().iter().collect();
    assert!(items.len() >= model.items.len(), "{path}: items missing");
    for (ns_item, item) in items.iter().zip(&model.items) {
        let title = ns_item.title().to_string();
        match item {
            Item::Separator => assert!(ns_item.isSeparatorItem(), "{path}: {title} is no line"),
            Item::Header(text) => assert_eq!(&title, text, "{path}"),
            Item::Entry(entry) => {
                assert_eq!(title, entry.title, "{path}");
                assert_eq!(ns_item.isEnabled(), entry.enabled, "{path}: {title}");
                if entry.command == MenuCommand::Standard(Standard::Services) {
                    assert!(ns_item.submenu().is_some(), "Services is the system's");
                } else {
                    assert!(ns_item.action().is_some(), "{path}: {title} runs nothing");
                }
            }
            Item::Submenu(submenu) => {
                assert_eq!(title, submenu.title, "{path}");
                let child = ns_item.submenu().expect("a submenu");
                assert_same(&child, &submenu.menu, &format!("{path} ▸ {title}"));
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn menu_bar(mtm: objc2::MainThreadMarker) {
    use std::sync::Mutex;

    use meltty_app::command_palette::Situation;
    use meltty_app::menu::bar::{BarState, menu_bar};
    use meltty_app::menu::modes::{ModeToggle, TermState};
    use meltty_app::menu::{Keys, MenuChoice, MenuCommand};
    use meltty_app::platform;
    use meltty_config::{Action, Keybindings, Platform};
    use meltty_term::TermModes;
    use objc2_app_kit::{NSApplication, NSControlStateValueOn, NSEventModifierFlags};

    static CHOSEN: Mutex<Vec<MenuChoice>> = Mutex::new(Vec::new());
    platform::on_menu_choice(Box::new(|choice| {
        CHOSEN.lock().unwrap().push(choice);
    }));
    let table = Keybindings::defaults(Platform::MacOs);
    platform::install_menu_bar(&table);
    let app = NSApplication::sharedApplication(mtm);
    let main = app.mainMenu().expect("a menu bar");
    let keys = Keys {
        keybindings: &table,
        platform: Platform::MacOs,
    };
    // No window yet: what the model gives without one.
    assert_same(&main, &menu_bar(&keys, &BarState::default()), "bar");
    let titles: Vec<String> = main
        .itemArray()
        .iter()
        .map(|i| i.title().to_string())
        .collect();
    assert_eq!(
        titles,
        ["meltty", "Shell", "Edit", "View", "Pane", "Window", "Help"]
    );
    let submenu = |title: &str| {
        let index = titles.iter().position(|t| t == title).unwrap();
        main.itemArray().objectAtIndex(index).submenu().unwrap()
    };
    // The system's menus: Help gets the search field, Window the list
    // of windows, Services the services.
    let help = submenu("Help");
    assert!(app.helpMenu().is_some_and(|m| *m == *help), "the Help menu");
    let window = submenu("Window");
    assert!(
        app.windowsMenu().is_some_and(|m| *m == *window),
        "the Window menu"
    );
    assert!(app.servicesMenu().is_some(), "the Services menu");

    // A terminal window in front: its state shows as the menus open.
    let situation = Situation {
        panes: 2,
        tabs: 2,
        active_tab: 0,
        can_undo_close: false,
        has_selection: false,
        font_size: 13.0,
        configured_font_size: 13.0,
        font_sizes: (4.0, 256.0),
        mac: true,
    };
    let state = BarState {
        situation: Some(situation),
        broadcasting: true,
        tabs: vec!["zsh".into(), "htop".into()],
        terminal: Some(TermState {
            modes: TermModes::BRACKETED_PASTE,
            ..TermState::default()
        }),
        ..BarState::default()
    };
    platform::update_menu_bar(|| state.clone());
    // Choosing an item brings its menu up to date first, as opening it
    // does, and sends the item's command to the event loop.
    assert_eq!(
        platform::choose_menu_bar_item(&["Pane", "Broadcast Input"]),
        Some(true)
    );
    assert_same(&main, &menu_bar(&keys, &state), "bar (window)");
    let pane = submenu("Pane");
    let broadcast = pane
        .itemArray()
        .iter()
        .find(|i| i.title().to_string() == "Broadcast Input")
        .unwrap();
    assert_eq!(broadcast.state(), NSControlStateValueOn, "checked");
    assert_eq!(broadcast.keyEquivalent().to_string(), "i");
    assert_eq!(
        broadcast.keyEquivalentModifierMask(),
        NSEventModifierFlags::Command | NSEventModifierFlags::Option
    );
    // Terminal State lists the modes on, and comes and goes with them.
    assert_eq!(
        platform::choose_menu_bar_item(&["Pane", "Terminal State", "Bracketed Paste"]),
        Some(true)
    );
    assert_eq!(
        platform::choose_menu_bar_item(&["Window", "Go to Tab", "htop"]),
        Some(true)
    );
    assert_eq!(
        platform::choose_menu_bar_item(&["Pane", "Nothing"]),
        Some(false)
    );
    // Keybindings changed: the keys shown follow.
    let mut table = table.clone();
    table.unbind("cmd+alt+i".parse().unwrap());
    table.bind("cmd+shift+b".parse().unwrap(), Action::ToggleBroadcastInput);
    platform::set_menu_keys(&table);
    assert_eq!(
        platform::choose_menu_bar_item(&["Pane", "Broadcast Input"]),
        Some(true)
    );
    assert_eq!(broadcast.keyEquivalent().to_string(), "b");
    assert_eq!(
        broadcast.keyEquivalentModifierMask(),
        NSEventModifierFlags::Command | NSEventModifierFlags::Shift
    );
    assert_eq!(
        *CHOSEN.lock().unwrap(),
        [
            MenuChoice::Bar(MenuCommand::Action(Action::ToggleBroadcastInput)),
            MenuChoice::Bar(MenuCommand::Mode(ModeToggle::BracketedPaste)),
            MenuChoice::Bar(MenuCommand::Action(Action::GotoTab(2))),
            MenuChoice::Bar(MenuCommand::Action(Action::ToggleBroadcastInput)),
        ]
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {}
