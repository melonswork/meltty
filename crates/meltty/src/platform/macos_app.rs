//! AppKit glue: the application menu's Quit item and key equivalents,
//! the alert sound and hiding the app (hotkey).

use std::sync::OnceLock;

use meltty_config::{Action, Keybindings};
use meltty_input::{Key, KeyCombo, Modifiers};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSBeep, NSEventModifierFlags};
use objc2_foundation::NSString;

/// What the menu's Quit item does instead of terminating the app.
static ON_QUIT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `QuitTarget`
    // does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MelttyQuitTarget"]
    struct QuitTarget;

    impl QuitTarget {
        #[unsafe(method(melttyQuit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            if let Some(on_quit) = ON_QUIT.get() {
                on_quit();
            }
        }
    }
);

impl QuitTarget {
    fn new(mtm: MainThreadMarker) -> Retained<QuitTarget> {
        let this = QuitTarget::alloc(mtm).set_ivars(());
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
    let target = QuitTarget::new(mtm);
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

/// Give the application menu's Hide, Hide Others and Quit items the key
/// equivalents of their actions in `keybindings`, or none when the action
/// has no Command combo. AppKit offers a key to the menu before the window
/// sees it, so winit's fixed cmd+h, cmd+alt+h and cmd+q would win over
/// any rebinding or `"none"`. Call on the main thread after
/// [`intercept_quit`] and whenever the keybindings change.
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
            let (key, mask) = keybindings
                .combos_for(&action)
                .find_map(key_equivalent)
                .unwrap_or_else(|| (String::new(), NSEventModifierFlags::empty()));
            log::debug!("menu item {action}: key equivalent {key:?} {mask:?}");
            item.setKeyEquivalent(&NSString::from_str(&key));
            item.setKeyEquivalentModifierMask(mask);
        }
    }
}

/// The action of a menu item winit's application menu has.
fn menu_action(selector: Sel) -> Option<Action> {
    if selector == sel!(melttyQuit:) || selector == sel!(terminate:) {
        Some(Action::Quit)
    } else if selector == sel!(hide:) {
        Some(Action::Hide)
    } else if selector == sel!(hideOtherApplications:) {
        Some(Action::HideOthers)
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

    fn menu_key(
        keybindings: &Keybindings,
        action: &Action,
    ) -> Option<(String, NSEventModifierFlags)> {
        keybindings.combos_for(action).find_map(key_equivalent)
    }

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
    fn menu_actions_by_selector() {
        assert_eq!(menu_action(sel!(terminate:)), Some(Action::Quit));
        assert_eq!(menu_action(sel!(melttyQuit:)), Some(Action::Quit));
        assert_eq!(menu_action(sel!(hide:)), Some(Action::Hide));
        assert_eq!(
            menu_action(sel!(hideOtherApplications:)),
            Some(Action::HideOthers)
        );
        assert_eq!(menu_action(sel!(unhideAllApplications:)), None);
    }
}
