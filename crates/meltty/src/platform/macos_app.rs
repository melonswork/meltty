//! AppKit glue: the alert sound and hiding the app (hotkey). The menus
//! are in `macos_menu`.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSBeep};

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
