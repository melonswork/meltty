//! AppKit glue: the application menu's Quit item and key equivalents, the
//! alert sound and hiding the app (hotkey).

use std::sync::OnceLock;

use meltty_config::{Action, Keybindings};
use meltty_input::KeyCombo;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSBeep};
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

/// The items of winit's application menu that have a key equivalent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuKey {
    /// Hide meltty: cmd+h.
    Hide,
    /// Hide Others: cmd+alt+h.
    HideOthers,
    /// Quit meltty: cmd+q.
    Quit,
}

impl MenuKey {
    /// The item an action selector belongs to.
    fn of(action: Sel) -> Option<MenuKey> {
        if action == sel!(hide:) {
            Some(MenuKey::Hide)
        } else if action == sel!(hideOtherApplications:) {
            Some(MenuKey::HideOthers)
        } else if action == sel!(terminate:) || action == sel!(melttyQuit:) {
            Some(MenuKey::Quit)
        } else {
            None
        }
    }

    /// The key equivalent winit gives the item (its modifiers stay set).
    fn key(self) -> &'static str {
        match self {
            MenuKey::Hide | MenuKey::HideOthers => "h",
            MenuKey::Quit => "q",
        }
    }

    /// The combo the key equivalent is.
    fn combo(self) -> KeyCombo {
        let combo = match self {
            MenuKey::Hide => "cmd+h",
            MenuKey::HideOthers => "cmd+alt+h",
            MenuKey::Quit => "cmd+q",
        };
        // Invariant: the literals above parse.
        combo.parse().expect("menu key combo parses")
    }

    /// Whether the item keeps its key equivalent with `table`: AppKit
    /// gives key equivalents to the menu before the window sees the key,
    /// so the item lets go of a combo the table binds to something else
    /// or unbinds (`"none"`).
    fn kept(self, table: &Keybindings) -> bool {
        let combo = self.combo();
        match table.get(&combo) {
            Some(binding) => self == MenuKey::Quit && binding.action == Action::Quit,
            None => !table.is_unbound(&combo),
        }
    }
}

/// Give the application menu's key equivalents (cmd+h, cmd+alt+h,
/// cmd+q) to the keybinding table where it binds or unbinds them, and
/// back where it does not. Call on the main thread once the menu exists
/// and whenever the keybindings change.
pub fn sync_menu_keys(table: &Keybindings) {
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
            let Some(key) = item.action().and_then(MenuKey::of) else {
                continue;
            };
            let kept = key.kept(table);
            if !kept {
                log::debug!("menu: {} left to the keybindings", key.combo());
            }
            let equivalent = if kept { key.key() } else { "" };
            item.setKeyEquivalent(&NSString::from_str(equivalent));
        }
    }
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

    fn combo(s: &str) -> KeyCombo {
        s.parse().unwrap()
    }

    #[test]
    fn menu_keys_stay_with_the_defaults() {
        let table = Keybindings::defaults(Platform::MacOs);
        for key in [MenuKey::Hide, MenuKey::HideOthers, MenuKey::Quit] {
            assert!(key.kept(&table), "{key:?}");
        }
        // Without inherited defaults the menu still hides and quits.
        assert!(MenuKey::Quit.kept(&Keybindings::empty()));
    }

    #[test]
    fn menu_keys_yield_to_bindings_and_unbindings() {
        let mut table = Keybindings::defaults(Platform::MacOs);
        table.bind(combo("cmd+h"), Action::SplitRight);
        table.unbind(combo("cmd+q"));
        table.bind(combo("cmd+alt+h"), Action::Quit);
        assert!(!MenuKey::Hide.kept(&table));
        assert!(!MenuKey::Quit.kept(&table));
        assert!(!MenuKey::HideOthers.kept(&table));
    }

    #[test]
    fn menu_keys_are_known_by_their_selectors() {
        assert_eq!(MenuKey::of(sel!(hide:)), Some(MenuKey::Hide));
        assert_eq!(
            MenuKey::of(sel!(hideOtherApplications:)),
            Some(MenuKey::HideOthers)
        );
        assert_eq!(MenuKey::of(sel!(terminate:)), Some(MenuKey::Quit));
        assert_eq!(MenuKey::of(sel!(melttyQuit:)), Some(MenuKey::Quit));
        assert_eq!(MenuKey::of(sel!(unhideAllApplications:)), None);
        assert_eq!(MenuKey::Quit.combo(), combo("cmd+q"));
    }
}
