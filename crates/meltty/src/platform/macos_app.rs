//! AppKit glue: the application menu's Quit item, the alert sound and
//! hiding the app (hotkey).

use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSBeep};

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
