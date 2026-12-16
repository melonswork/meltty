//! AppKit glue: the application menu's Quit, Settings… and Secure Keyboard
//! Entry items and their key equivalents, the alert sound and hiding the
//! app (hotkey).

use std::sync::OnceLock;

use meltty_config::{Action, Keybindings};
use meltty_input::{Key, KeyCombo, Modifiers};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSBeep, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags,
    NSMenu, NSMenuItem,
};
use objc2_foundation::NSString;

/// What the menu's Quit item does instead of terminating the app.
static ON_QUIT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// What the menu's Secure Keyboard Entry item does.
static ON_SECURE_INPUT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// What the menu's Settings… item does.
static ON_SETTINGS: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// The title of the Settings… item (macOS 13 and later name it so).
const SETTINGS_TITLE: &str = "Settings…";

/// The title of the Secure Keyboard Entry item (iTerm2's and Terminal's).
const SECURE_INPUT_TITLE: &str = "Secure Keyboard Entry";

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `MenuTarget`
    // does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MelttyMenuTarget"]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(melttyQuit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            if let Some(on_quit) = ON_QUIT.get() {
                on_quit();
            }
        }

        #[unsafe(method(melttyToggleSecureInput:))]
        fn toggle_secure_input(&self, _sender: Option<&AnyObject>) {
            if let Some(on_toggle) = ON_SECURE_INPUT.get() {
                on_toggle();
            }
        }

        #[unsafe(method(melttyOpenSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            if let Some(on_open) = ON_SETTINGS.get() {
                on_open();
            }
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<MenuTarget> {
        let this = MenuTarget::alloc(mtm).set_ivars(());
        // SAFETY: `init` is NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Make the application menu's Quit item (and its cmd+q) call `on_quit`
/// instead of terminating right away, so meltty can ask first. Quitting
/// from the Dock or at logout still terminates. Call on the main thread
/// once the menu exists (from the first `NewEvents`); later calls do
/// nothing.
pub fn intercept_quit(on_quit: Box<dyn Fn() + Send + Sync>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if ON_QUIT.set(on_quit).is_err() {
        return;
    }
    let app = NSApplication::sharedApplication(mtm);
    let Some(menu) = app.mainMenu() else {
        return;
    };
    let target = MenuTarget::new(mtm);
    let mut found = false;
    for top in menu.itemArray().iter() {
        let Some(submenu) = top.submenu() else {
            continue;
        };
        for item in submenu.itemArray().iter() {
            if item.action() == Some(sel!(terminate:)) {
                // SAFETY: `target` responds to `melttyQuit:`, which takes the
                // sender like every menu action, and stays alive (below).
                unsafe {
                    item.setTarget(Some(&target));
                    item.setAction(Some(sel!(melttyQuit:)));
                }
                found = true;
            }
        }
    }
    if found {
        // Menu items hold their target weakly: it lives as long as the app.
        std::mem::forget(target);
    } else {
        log::debug!("no Quit item in the application menu");
    }
}

/// The application menu (the one named after the app), if it exists.
fn app_menu(mtm: MainThreadMarker) -> Option<Retained<NSMenu>> {
    let menu = NSApplication::sharedApplication(mtm).mainMenu()?;
    menu.itemArray().iter().next()?.submenu()
}

/// Add a Secure Keyboard Entry item to the application menu, before
/// Hide, as iTerm2 and Terminal have it; choosing it calls `on_toggle`.
/// Call on the main thread once the menu exists; later calls do nothing.
pub fn add_secure_input_item(on_toggle: Box<dyn Fn() + Send + Sync>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if ON_SECURE_INPUT.set(on_toggle).is_err() {
        return;
    }
    let Some(menu) = app_menu(mtm) else {
        return;
    };
    let hide = menu
        .itemArray()
        .iter()
        .position(|item| item.action() == Some(sel!(hide:)));
    let Some(at) = hide.and_then(|i| isize::try_from(i).ok()) else {
        log::debug!("no Hide item in the application menu");
        return;
    };
    let target = MenuTarget::new(mtm);
    // SAFETY: `melttyToggleSecureInput:` is a method of `MenuTarget`.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(SECURE_INPUT_TITLE),
            Some(sel!(melttyToggleSecureInput:)),
            &NSString::from_str(""),
        )
    };
    // SAFETY: `target` responds to the item's action and stays alive
    // (below).
    unsafe { item.setTarget(Some(&target)) };
    menu.insertItem_atIndex(&item, at);
    menu.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), at + 1);
    // Menu items hold their target weakly: it lives as long as the app.
    std::mem::forget(target);
}

/// Add a Settings… item to the application menu after About, where every
/// Mac app has it; choosing it calls `on_open`. Its key equivalent comes
/// from the keybindings ([`sync_menu_keys`]). Call on the main thread
/// once the menu exists; later calls do nothing.
pub fn add_settings_item(on_open: Box<dyn Fn() + Send + Sync>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if ON_SETTINGS.set(on_open).is_err() {
        return;
    }
    let Some(menu) = app_menu(mtm) else {
        return;
    };
    let about = menu
        .itemArray()
        .iter()
        .position(|item| item.action() == Some(sel!(orderFrontStandardAboutPanel:)));
    // After About and its separator, else at the top.
    let at = about.map_or(0, |i| i + 2).min(menu.itemArray().count());
    let Ok(at) = isize::try_from(at) else {
        return;
    };
    let target = MenuTarget::new(mtm);
    // SAFETY: `melttyOpenSettings:` is a method of `MenuTarget`.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(SETTINGS_TITLE),
            Some(sel!(melttyOpenSettings:)),
            &NSString::from_str(""),
        )
    };
    // SAFETY: `target` responds to the item's action and stays alive
    // (below).
    unsafe { item.setTarget(Some(&target)) };
    menu.insertItem_atIndex(&item, at);
    menu.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), at + 1);
    // Menu items hold their target weakly: it lives as long as the app.
    std::mem::forget(target);
}

/// Tick (or untick) the Secure Keyboard Entry item.
pub fn check_secure_input_item(on: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(menu) = app_menu(mtm) else {
        return;
    };
    let state = if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    };
    for item in menu.itemArray().iter() {
        if item.action() == Some(sel!(melttyToggleSecureInput:)) {
            item.setState(state);
        }
    }
}

/// Give the application menu's Settings…, Hide, Hide Others and Quit
/// items the key equivalents of their actions in `keybindings`
/// ([`menu_key`]). AppKit offers a key to the menu before the window sees
/// it, so winit's fixed cmd+h, cmd+alt+h and cmd+q would win over any
/// rebinding or `"none"`. Call on the main thread after [`intercept_quit`]
/// and [`add_settings_item`], and whenever the keybindings change.
pub fn sync_menu_keys(keybindings: &Keybindings) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(menu) = NSApplication::sharedApplication(mtm).mainMenu() else {
        return;
    };
    for top in menu.itemArray().iter() {
        let Some(submenu) = top.submenu() else {
            continue;
        };
        for item in submenu.itemArray().iter() {
            let Some(action) = item.action().and_then(menu_action) else {
                continue;
            };
            let (key, mask) = menu_key(keybindings, &action)
                .unwrap_or_else(|| (String::new(), NSEventModifierFlags::empty()));
            log::debug!("menu item {action}: key equivalent {key:?} {mask:?}");
            item.setKeyEquivalent(&NSString::from_str(&key));
            item.setKeyEquivalentModifierMask(mask);
        }
    }
}

/// The key equivalent of the menu item for `action`: the first Command
/// combo bound to it, else the item's own macOS key (cmd+h, cmd+alt+h,
/// cmd+q, cmd+,) while `keybindings` neither binds nor unbinds that combo, so
/// the menu still hides and quits without inherited defaults
/// (`keybindings_inherit_defaults = false`). `None`: no key.
fn menu_key(keybindings: &Keybindings, action: &Action) -> Option<(String, NSEventModifierFlags)> {
    keybindings
        .combos_for(action)
        .find_map(key_equivalent)
        .or_else(|| {
            let combo = standard_combo(action)?;
            let free = keybindings.get(&combo).is_none() && !keybindings.is_unbound(&combo);
            free.then(|| key_equivalent(combo)).flatten()
        })
}

/// The key equivalent macOS (and winit's menu) gives the item for
/// `action`.
fn standard_combo(action: &Action) -> Option<KeyCombo> {
    let combo = match action {
        Action::Hide => "cmd+h",
        Action::HideOthers => "cmd+alt+h",
        Action::Quit => "cmd+q",
        Action::OpenSettings => "cmd+,",
        _ => return None,
    };
    combo.parse().ok()
}

/// The action of a menu item winit's application menu has.
fn menu_action(selector: Sel) -> Option<Action> {
    if selector == sel!(melttyQuit:) || selector == sel!(terminate:) {
        Some(Action::Quit)
    } else if selector == sel!(hide:) {
        Some(Action::Hide)
    } else if selector == sel!(hideOtherApplications:) {
        Some(Action::HideOthers)
    } else if selector == sel!(melttyOpenSettings:) {
        Some(Action::OpenSettings)
    } else {
        None
    }
}

/// A combo as a menu key equivalent: a character with Command and any of
/// Shift, Option and Control.
fn key_equivalent(combo: KeyCombo) -> Option<(String, NSEventModifierFlags)> {
    let Key::Char(c) = combo.key else {
        return None;
    };
    if c.is_control()
        || !combo.mods.contains(Modifiers::SUPER)
        || combo.mods.intersects(Modifiers::HYPER | Modifiers::META)
    {
        return None;
    }
    let mut mask = NSEventModifierFlags::Command;
    for (ours, theirs) in [
        (Modifiers::SHIFT, NSEventModifierFlags::Shift),
        (Modifiers::ALT, NSEventModifierFlags::Option),
        (Modifiers::CTRL, NSEventModifierFlags::Control),
    ] {
        if combo.mods.contains(ours) {
            mask |= theirs;
        }
    }
    Some((c.to_string(), mask))
}

/// Play the system alert sound.
pub fn beep() {
    NSBeep();
}

/// Global hotkeys can be registered.
pub fn global_hotkeys(_event_loop: &winit::event_loop::ActiveEventLoop) -> bool {
    true
}

/// How long after losing the keyboard focus meltty still counts as in
/// front for a hotkey press: not at all. Carbon hot keys leave the focus
/// alone, so a focus loss before the press means meltty is in the
/// background (another app came to the front, or the hotkey hid meltty).
pub const HOTKEY_FOCUS_GRACE: std::time::Duration = std::time::Duration::ZERO;

/// Files dropped on a window arrive.
pub fn file_drops(_event_loop: &winit::event_loop::ActiveEventLoop) -> bool {
    true
}

/// Hide the whole app (cmd+h). Returns whether it did (so the caller need
/// not hide the windows one by one).
pub fn hide_application() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    NSApplication::sharedApplication(mtm).hide(None);
    true
}

/// Hide the other applications (cmd+alt+h).
pub fn hide_other_applications() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    NSApplication::sharedApplication(mtm).hideOtherApplications(None);
}

/// Unhide the app and make it the active one.
pub fn show_application() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.unhide(None);
    #[allow(deprecated)] // `activate` alone does not steal the focus.
    app.activateIgnoringOtherApps(true);
}

#[cfg(test)]
mod tests {
    use meltty_config::Platform;

    use super::*;

    #[test]
    fn menu_items_take_their_keys_from_the_keybindings() {
        let mut table = Keybindings::defaults(Platform::MacOs);
        let cmd = NSEventModifierFlags::Command;
        assert_eq!(menu_key(&table, &Action::Quit), Some(("q".into(), cmd)));
        assert_eq!(menu_key(&table, &Action::Hide), Some(("h".into(), cmd)));
        assert_eq!(
            menu_key(&table, &Action::HideOthers),
            Some(("h".into(), cmd | NSEventModifierFlags::Option))
        );
        assert_eq!(
            menu_key(&table, &Action::OpenSettings),
            Some((",".into(), cmd))
        );
        // Unbound: the menu leaves cmd+q to the keybinding table.
        table.unbind("cmd+q".parse().unwrap());
        assert_eq!(menu_key(&table, &Action::Quit), None);
        // Rebound.
        table.bind("cmd+shift+q".parse().unwrap(), Action::Quit);
        assert_eq!(
            menu_key(&table, &Action::Quit),
            Some(("q".into(), cmd | NSEventModifierFlags::Shift))
        );
        // Only Command combos of character keys make key equivalents.
        table.bind("ctrl+h".parse().unwrap(), Action::Hide);
        table.bind("cmd+f1".parse().unwrap(), Action::Hide);
        table.unbind("cmd+h".parse().unwrap());
        assert_eq!(menu_key(&table, &Action::Hide), None);
    }

    #[test]
    fn menu_items_keep_their_keys_without_inherited_defaults() {
        let mut table = Keybindings::empty();
        let cmd = NSEventModifierFlags::Command;
        assert_eq!(menu_key(&table, &Action::Quit), Some(("q".into(), cmd)));
        assert_eq!(menu_key(&table, &Action::Hide), Some(("h".into(), cmd)));
        assert_eq!(
            menu_key(&table, &Action::HideOthers),
            Some(("h".into(), cmd | NSEventModifierFlags::Option))
        );
        // A combo the table binds to something else or unbinds is not
        // the menu's.
        table.bind("cmd+h".parse().unwrap(), Action::SplitRight);
        assert_eq!(menu_key(&table, &Action::Hide), None);
        table.unbind("cmd+q".parse().unwrap());
        assert_eq!(menu_key(&table, &Action::Quit), None);
        // A combo bound to the action wins over the standard one.
        table.bind("cmd+shift+h".parse().unwrap(), Action::HideOthers);
        assert_eq!(
            menu_key(&table, &Action::HideOthers),
            Some(("h".into(), cmd | NSEventModifierFlags::Shift))
        );
    }

    #[test]
    fn menu_actions_by_selector() {
        assert_eq!(menu_action(sel!(terminate:)), Some(Action::Quit));
        assert_eq!(menu_action(sel!(melttyQuit:)), Some(Action::Quit));
        assert_eq!(menu_action(sel!(hide:)), Some(Action::Hide));
        assert_eq!(
            menu_action(sel!(hideOtherApplications:)),
            Some(Action::HideOthers)
        );
        assert_eq!(
            menu_action(sel!(melttyOpenSettings:)),
            Some(Action::OpenSettings)
        );
        assert_eq!(menu_action(sel!(unhideAllApplications:)), None);
    }
}
