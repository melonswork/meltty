//! The window buttons (the traffic lights) in a unified title row.
//!
//! AppKit lays its title bar out at the top of the window with the
//! buttons in its middle, and puts them back there whenever it lays the
//! title bar out again (title changes, resizes, the key window changing),
//! so moving them by hand flickers. A row taller than the title bar (a
//! big font) instead gets a taller title bar the way AppKit offers one:
//! an empty toolbar in the unified compact style, which makes the title
//! bar 40 pt high with the buttons in its middle and draws nothing under
//! a transparent title bar. The row is then as high as that title bar
//! (or the text needs). Where the buttons are is read from their frames,
//! so the tabs start right of them whatever size and spacing the system
//! gives them.
//!
//! The content view under a transparent title bar lets the window server
//! move the window when the title bar's part of it is dragged (it is not
//! opaque). In a unified row that would move the window when a tab is
//! dragged to reorder it, so the content view of a unified window does
//! not: meltty moves the window itself, from the row's empty space.

use std::ffi::CString;
use std::sync::{Mutex, Once};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{ClassType, Encode, MainThreadMarker, MainThreadOnly, Message, msg_send, sel};
use objc2_app_kit::{
    NSToolbar, NSView, NSWindow, NSWindowButton, NSWindowStyleMask, NSWindowToolbarStyle,
};
use objc2_foundation::ns_string;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::platform::ButtonsExtent;

/// The three buttons, left to right.
const BUTTONS: [NSWindowButton; 3] = [
    NSWindowButton::CloseButton,
    NSWindowButton::MiniaturizeButton,
    NSWindowButton::ZoomButton,
];

/// The windows (by address) whose content views do not let the window
/// server move them, once for every [`TitleButtons`] of theirs.
static UNIFIED_WINDOWS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The system's window buttons of a window with a unified row.
#[derive(Debug)]
pub struct TitleButtons {
    window: Option<Retained<NSWindow>>,
    /// The empty toolbar that makes the title bar taller, while it is set.
    toolbar: Option<Retained<NSToolbar>>,
}

impl TitleButtons {
    /// The buttons of `window`. Its title bar no longer moves the window
    /// by itself.
    pub fn new(window: &Window) -> TitleButtons {
        let window = ns_window(window);
        if let Some(window) = &window {
            keep_drags_in_content(window);
            if let Ok(mut set) = UNIFIED_WINDOWS.lock() {
                set.push(address(window));
            }
        }
        TitleButtons {
            window,
            toolbar: None,
        }
    }

    /// Make the title bar tall enough for a row whose text needs `needed`
    /// points (a line and a little room), where AppKit can (the plain
    /// title bar, else the compact toolbar's), and say where the buttons are and how high the title
    /// bar is. `None` in fullscreen, where the title bar is not in the
    /// window (nor is the toolbar: fullscreen would keep it over the
    /// row), and when the window has no buttons.
    pub fn place(&mut self, needed: f32, fullscreen: bool) -> Option<ButtonsExtent> {
        let mtm = MainThreadMarker::new()?;
        let window = self.window.clone()?;
        let taller = !fullscreen && needed > super::titlebar_height();
        match (taller, self.toolbar.is_some()) {
            (true, false) => {
                let toolbar = NSToolbar::initWithIdentifier(
                    NSToolbar::alloc(mtm),
                    ns_string!("meltty.title-row"),
                );
                window.setToolbar(Some(&toolbar));
                window.setToolbarStyle(NSWindowToolbarStyle::UnifiedCompact);
                self.toolbar = Some(toolbar);
            }
            (false, true) => {
                window.setToolbar(None);
                self.toolbar = None;
            }
            _ => {}
        }
        if fullscreen || window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            return None;
        }
        extent(&window)
    }
}

impl Drop for TitleButtons {
    /// Leave the title bar as AppKit lays it out for the window (the row
    /// switched to another title bar, or the window closed).
    fn drop(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        if let Ok(mut set) = UNIFIED_WINDOWS.lock() {
            unregister(&mut set, address(window));
        }
        if self.toolbar.take().is_some() && MainThreadMarker::new().is_some() {
            window.setToolbar(None);
        }
    }
}

/// What [`UNIFIED_WINDOWS`] knows `window` by.
fn address(window: &NSWindow) -> usize {
    std::ptr::from_ref(window) as usize
}

/// Take one of `address`'s entries out of `set`. A row switched for
/// another of the same window registers the new buttons before the old
/// ones are dropped, so the window stays in the set.
fn unregister(set: &mut Vec<usize>, address: usize) {
    if let Some(index) = set.iter().position(|&w| w == address) {
        set.swap_remove(index);
    }
}

/// The AppKit window behind winit's `window`.
pub(super) fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    MainThreadMarker::new()?;
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: winit's handle points at its content view, alive as long as
    // the window; this runs on the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window().map(|w| w.retain())
}

/// Where the buttons are, from their frames in the window, and how high
/// the title bar they are in is.
fn extent(window: &NSWindow) -> Option<ButtonsExtent> {
    let mut left = f64::MAX;
    let mut right = f64::MIN;
    let mut height = 0.0f64;
    for kind in BUTTONS {
        let Some(button) = window.standardWindowButton(kind) else {
            continue;
        };
        if button.isHidden() {
            continue;
        }
        let rect = button.convertRect_toView(button.bounds(), None);
        left = left.min(rect.origin.x);
        right = right.max(rect.origin.x + rect.size.width);
        // SAFETY: reading the view hierarchy on the main thread.
        if let Some(titlebar) = unsafe { button.superview() } {
            height = height.max(titlebar.frame().size.height);
        }
    }
    (left < right && left >= 0.0).then_some(ButtonsExtent {
        left: left as f32,
        right: right as f32,
        height: height as f32,
    })
}

/// Make the content views of unified windows keep drags in their title
/// bar part: their class answers `mouseDownCanMoveWindow` with NO for
/// those windows and as `NSView` does for the others. Done once, for the
/// class of `window`'s content view (winit's).
fn keep_drags_in_content(window: &NSWindow) {
    static ONCE: Once = Once::new();
    let Some(view) = window.contentView() else {
        return;
    };
    let class: &AnyClass = view.class();
    ONCE.call_once(|| {
        let Ok(types) = CString::new(format!(
            "{}{}{}",
            Bool::ENCODING,
            <&AnyObject>::ENCODING,
            Sel::ENCODING
        )) else {
            return;
        };
        let method: unsafe extern "C-unwind" fn(&NSView, Sel) -> Bool = mouse_down_can_move_window;
        // SAFETY: the function has the method's signature (self, _cmd,
        // returning BOOL) and the type string says so. Adding a method
        // only gives the class its own version of one NSView has; if it
        // already has one, nothing changes.
        let added = unsafe {
            objc2::ffi::class_addMethod(
                std::ptr::from_ref(class).cast_mut(),
                sel!(mouseDownCanMoveWindow),
                std::mem::transmute::<unsafe extern "C-unwind" fn(&NSView, Sel) -> Bool, Imp>(
                    method,
                ),
                types.as_ptr(),
            )
        };
        if !added.as_bool() {
            log::debug!("title row: the content view decides window drags itself");
        }
    });
}

/// `-[WinitView mouseDownCanMoveWindow]`: NO in unified windows,
/// otherwise what `NSView` answers.
unsafe extern "C-unwind" fn mouse_down_can_move_window(this: &NSView, _cmd: Sel) -> Bool {
    let unified = this.window().is_some_and(|window| {
        UNIFIED_WINDOWS
            .lock()
            .is_ok_and(|set| set.contains(&address(&window)))
    });
    if unified {
        return Bool::NO;
    }
    // SAFETY: NSView implements the method; `this` is an NSView.
    let inherited: bool =
        unsafe { msg_send![super(this, NSView::class()), mouseDownCanMoveWindow] };
    Bool::new(inherited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_stays_unified_while_any_of_its_rows_is_alive() {
        let mut set = vec![1, 2];
        // A new row for window 1 registers before the old one is dropped.
        set.push(1);
        unregister(&mut set, 1);
        assert!(set.contains(&1), "the new row keeps the window");
        unregister(&mut set, 1);
        assert_eq!(set, [2]);
        unregister(&mut set, 1);
        assert_eq!(set, [2], "nothing left to take");
    }
}
