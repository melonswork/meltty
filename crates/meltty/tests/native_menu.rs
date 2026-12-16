//! The native context menu (macOS) built from the menu model: titles,
//! headers, separators, submenus, check marks, disabled items, the keys
//! shown, and items that never act on those keys.
//!
//! AppKit's menus belong to the main thread, so this test has its own
//! `main` (no test harness) and runs there. On Linux there is nothing to
//! test: meltty draws its menus (see `render_menu.rs`).

#[cfg(target_os = "macos")]
fn main() {
    use meltty_app::menu::modes::ModeToggle;
    use meltty_app::menu::{Entry, Item, Menu, MenuCommand, Submenu};
    use meltty_config::Action;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSEventType,
        NSMenu,
    };
    use objc2_foundation::{NSPoint, NSString};

    let mtm = MainThreadMarker::new().expect("runs on the main thread");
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
        commands[copy.tag() as usize],
        MenuCommand::Action(Action::Copy)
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
        commands[zoom.tag() as usize],
        MenuCommand::Action(Action::ToggleZoom)
    );
    let submenu = items[6].submenu().expect("a submenu");
    let paste_mode = submenu.itemArray().iter().next().unwrap();
    assert_eq!(paste_mode.title().to_string(), "Bracketed Paste");
    assert_eq!(paste_mode.state(), NSControlStateValueOn);
    assert_eq!(
        commands[paste_mode.tag() as usize],
        MenuCommand::Mode(ModeToggle::BracketedPaste)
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
    println!("native_menu: ok");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
