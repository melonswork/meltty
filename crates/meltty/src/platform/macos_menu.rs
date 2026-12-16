//! Native menus (ADR 0008): the context menu as an `NSMenu` built from
//! the menu model.
//!
//! Items show their keys but never act on them: every menu is a
//! `MelttyMenu`, which hands key equivalents back to the window, so a key
//! goes through the keybinding table and the overlays like any other.
//!
//! A context menu tracks the mouse in a nested run loop. It is shown from
//! the run loop (`performSelector:afterDelay:`), not from inside winit's
//! event handler, so winit keeps delivering events while it is open:
//! panes go on reading their programs' output and windows redraw. The
//! item chosen goes to the event loop through [`ON_CHOOSE`].

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::Duration;

use meltty_input::{Key, KeyCombo, Modifiers, NamedKey};
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSMenu,
    NSMenuItem, NSView,
};
use objc2_foundation::{NSArray, NSPoint, NSString};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::menu::{Item, Menu, MenuChoice, MenuCommand};
use crate::pane::PaneId;

/// Where chosen items go (the event loop).
static ON_CHOOSE: OnceLock<Box<dyn Fn(MenuChoice) + Send + Sync>> = OnceLock::new();

/// How long a context menu stays open in a scripted run
/// (`MELTTY_DEBUG_ACTIONS`), which has no one to close it.
const SCRIPTED_MENU_TIME: Duration = Duration::from_secs(3);

/// A context menu about to be shown, or being shown.
struct Popup {
    menu: Retained<NSMenu>,
    view: Retained<NSView>,
    /// Where, in the view's (flipped) points.
    at: NSPoint,
    window: winit::window::WindowId,
    pane: PaneId,
    /// The items' commands, by tag.
    commands: Vec<MenuCommand>,
}

thread_local! {
    static POPUP: RefCell<Option<Popup>> = const { RefCell::new(None) };
    static TARGET: RefCell<Option<Retained<ItemTarget>>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSMenu may be subclassed; `MelttyMenu` adds no ivars and
    // does not implement `Drop`.
    #[unsafe(super(NSMenu, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MelttyMenu"]
    struct MelttyMenu;

    impl MelttyMenu {
        /// Keys are the keybinding table's: the items only show them.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, _event: &NSEvent) -> bool {
            false
        }
    }
);

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `ItemTarget`
    // does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MelttyMenuItemTarget"]
    struct ItemTarget;

    impl ItemTarget {
        #[unsafe(method(melttyContextItem:))]
        fn context_item(&self, sender: Option<&NSMenuItem>) {
            let Some(tag) = sender.and_then(|item| usize::try_from(item.tag()).ok()) else {
                return;
            };
            let choice = POPUP.with_borrow(|popup| {
                let popup = popup.as_ref()?;
                Some(MenuChoice::Context {
                    window: popup.window,
                    pane: popup.pane,
                    command: popup.commands.get(tag)?.clone(),
                })
            });
            if let (Some(choice), Some(on_choose)) = (choice, ON_CHOOSE.get()) {
                on_choose(choice);
            }
        }

        #[unsafe(method(melttyShowPopup:))]
        fn show_popup(&self, _sender: Option<&AnyObject>) {
            let shown = POPUP.with_borrow(|popup| {
                popup
                    .as_ref()
                    .map(|p| (p.menu.clone(), p.view.clone(), p.at))
            });
            let Some((menu, view, at)) = shown else {
                return;
            };
            if std::env::var_os(crate::script::DEBUG_ACTIONS_ENV).is_some() {
                cancel_after(&menu, SCRIPTED_MENU_TIME);
            }
            log::debug!("context menu: open ({} items)", menu.numberOfItems());
            // Tracks the mouse until the menu closes; the chosen item's
            // action runs before this returns.
            let chosen = menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(&view));
            log::debug!("context menu: closed (chosen: {chosen})");
        }
    }
);

impl ItemTarget {
    fn new(mtm: MainThreadMarker) -> Retained<ItemTarget> {
        let this = ItemTarget::alloc(mtm).set_ivars(());
        // SAFETY: `init` is NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// The one target of every item (items hold their target weakly).
    fn shared(mtm: MainThreadMarker) -> Retained<ItemTarget> {
        TARGET.with_borrow_mut(|target| target.get_or_insert_with(|| ItemTarget::new(mtm)).clone())
    }
}

impl MelttyMenu {
    fn new(mtm: MainThreadMarker, title: &str) -> Retained<MelttyMenu> {
        let this = MelttyMenu::alloc(mtm).set_ivars(());
        // SAFETY: `initWithTitle:` is NSMenu's designated initializer.
        unsafe { msg_send![super(this), initWithTitle: &*NSString::from_str(title)] }
    }
}

/// Send what is chosen in native menus to `on_choose`. Call once, before
/// any menu shows; later calls do nothing.
pub fn on_menu_choice(on_choose: Box<dyn Fn(MenuChoice) + Send + Sync>) {
    let _ = ON_CHOOSE.set(on_choose);
}

/// The system draws menus (an `NSMenu`), unless `MELTTY_DRAWN_MENU=1`
/// asks for the ones meltty draws (for scripted checks).
pub fn native_menus() -> bool {
    std::env::var_os("MELTTY_DRAWN_MENU").is_none_or(|v| v.is_empty() || v == "0")
}

/// Show `menu` as a context menu of `window` with its top left corner at
/// `at` (physical pixels from the top left of the content), its items
/// acting on `pane`. It shows once the event handler returns.
pub fn popup_menu(window: &Window, menu: &Menu, at: (f32, f32), pane: PaneId) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(view) = content_view(window) else {
        log::warn!("context menu: no content view");
        return;
    };
    let (ns_menu, commands) = build_context_menu(mtm, menu);
    let scale = window.scale_factor();
    let at = NSPoint::new(f64::from(at.0) / scale, f64::from(at.1) / scale);
    POPUP.set(Some(Popup {
        menu: ns_menu,
        view,
        at,
        window: window.id(),
        pane,
        commands,
    }));
    let target = ItemTarget::shared(mtm);
    // SAFETY: `melttyShowPopup:` is a method of `ItemTarget` taking the
    // (nil) object; the run loop retains the target until it runs.
    unsafe {
        let _: () = msg_send![
            &*target,
            performSelector: sel!(melttyShowPopup:),
            withObject: None::<&AnyObject>,
            afterDelay: 0.0f64
        ];
    }
}

/// Close `menu` after `time` if it is still open (in every run loop
/// mode, the menu's tracking included).
fn cancel_after(menu: &NSMenu, time: Duration) {
    let modes = NSArray::from_retained_slice(&[NSString::from_str("kCFRunLoopCommonModes")]);
    // SAFETY: `cancelTracking` takes no argument (the nil object is
    // ignored); the run loop retains the menu until then.
    unsafe {
        let _: () = msg_send![
            menu,
            performSelector: sel!(cancelTracking),
            withObject: None::<&AnyObject>,
            afterDelay: time.as_secs_f64(),
            inModes: &*modes
        ];
    }
}

/// The content view of `window`.
fn content_view(window: &Window) -> Option<Retained<NSView>> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => {
            // SAFETY: winit's AppKit handle points to the window's live
            // content view, on the main thread.
            let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
            Some(view.retain())
        }
        _ => None,
    }
}

/// `menu` as a context menu's `NSMenu`, and the commands of its items
/// by tag.
pub fn build_context_menu(
    mtm: MainThreadMarker,
    menu: &Menu,
) -> (Retained<NSMenu>, Vec<MenuCommand>) {
    let mut commands = Vec::new();
    let ns_menu = build_titled(mtm, "", menu, &mut commands, sel!(melttyContextItem:));
    (Retained::into_super(ns_menu), commands)
}

fn build_titled(
    mtm: MainThreadMarker,
    title: &str,
    menu: &Menu,
    commands: &mut Vec<MenuCommand>,
    action: objc2::runtime::Sel,
) -> Retained<MelttyMenu> {
    let ns_menu = MelttyMenu::new(mtm, title);
    ns_menu.setAutoenablesItems(false);
    let target = ItemTarget::shared(mtm);
    for item in &menu.items {
        let ns_item = match item {
            Item::Separator => NSMenuItem::separatorItem(mtm),
            Item::Header(text) => header_item(mtm, text),
            Item::Entry(entry) => {
                let (key, mask) = entry
                    .combo
                    .and_then(display_key_equivalent)
                    .unwrap_or_else(|| (String::new(), NSEventModifierFlags::empty()));
                // SAFETY: `action` is a method of `ItemTarget` taking the
                // sender, and the target outlives the menu (a
                // thread-local).
                let ns_item = unsafe {
                    let ns_item = NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str(&entry.title),
                        Some(action),
                        &NSString::from_str(&key),
                    );
                    ns_item.setTarget(Some(&target));
                    ns_item
                };
                ns_item.setKeyEquivalentModifierMask(mask);
                ns_item.setTag(isize::try_from(commands.len()).unwrap_or(isize::MAX));
                commands.push(entry.command.clone());
                ns_item.setEnabled(entry.enabled);
                if let Some(checked) = entry.checked {
                    ns_item.setState(if checked {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                }
                ns_item
            }
            Item::Submenu(submenu) => {
                // SAFETY: no action; the submenu does the work.
                let ns_item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str(&submenu.title),
                        None,
                        &NSString::from_str(""),
                    )
                };
                let child = build_titled(mtm, &submenu.title, &submenu.menu, commands, action);
                ns_item.setSubmenu(Some(&child));
                ns_item
            }
        };
        ns_menu.addItem(&ns_item);
    }
    ns_menu
}

/// A disabled line naming what a menu is about: a section header where
/// AppKit has them (macOS 14 and later), else a disabled item.
fn header_item(mtm: MainThreadMarker, text: &str) -> Retained<NSMenuItem> {
    let title = NSString::from_str(text);
    // SAFETY: `respondsToSelector:` asks the class whether it has the
    // class method.
    let has_headers: bool = unsafe {
        msg_send![
            NSMenuItem::class(),
            respondsToSelector: sel!(sectionHeaderWithTitle:)
        ]
    };
    let header = if has_headers {
        NSMenuItem::sectionHeaderWithTitle(&title, mtm)
    } else {
        // SAFETY: no action: the item only shows its title.
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &title,
                None,
                &NSString::from_str(""),
            )
        }
    };
    header.setEnabled(false);
    header
}

/// How a menu item shows `combo`: the key equivalent (a character, or
/// AppKit's private-use character for a named key) and its modifiers.
/// `None` for keys a menu cannot show.
pub fn display_key_equivalent(combo: KeyCombo) -> Option<(String, NSEventModifierFlags)> {
    if combo.mods.intersects(Modifiers::HYPER | Modifiers::META) {
        return None;
    }
    let key = match combo.key {
        Key::Char(c) if !c.is_control() => c.to_lowercase().collect(),
        Key::Char(_) => return None,
        Key::Named(named) => named_key_equivalent(named)?.to_string(),
    };
    let mut mask = NSEventModifierFlags::empty();
    for (ours, theirs) in [
        (Modifiers::SUPER, NSEventModifierFlags::Command),
        (Modifiers::SHIFT, NSEventModifierFlags::Shift),
        (Modifiers::ALT, NSEventModifierFlags::Option),
        (Modifiers::CTRL, NSEventModifierFlags::Control),
    ] {
        if combo.mods.contains(ours) {
            mask |= theirs;
        }
    }
    Some((key, mask))
}

/// The character AppKit shows for a named key in a menu.
fn named_key_equivalent(key: NamedKey) -> Option<char> {
    let code: u32 = match key {
        NamedKey::Enter => 0x0d,
        NamedKey::Tab => 0x09,
        NamedKey::Escape => 0x1b,
        NamedKey::Backspace => 0x08,
        NamedKey::Delete => 0x7f,
        NamedKey::ArrowUp => 0xF700,
        NamedKey::ArrowDown => 0xF701,
        NamedKey::ArrowLeft => 0xF702,
        NamedKey::ArrowRight => 0xF703,
        NamedKey::F(n @ 1..=35) => 0xF704 + u32::from(n - 1),
        NamedKey::Insert => 0xF727,
        NamedKey::Home => 0xF729,
        NamedKey::End => 0xF72B,
        NamedKey::PageUp => 0xF72C,
        NamedKey::PageDown => 0xF72D,
        _ => return None,
    };
    char::from_u32(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(s: &str) -> KeyCombo {
        s.parse().unwrap()
    }

    #[test]
    fn items_show_their_keys() {
        let cmd = NSEventModifierFlags::Command;
        assert_eq!(
            display_key_equivalent(combo("cmd+shift+d")),
            Some(("d".into(), cmd | NSEventModifierFlags::Shift))
        );
        assert_eq!(
            display_key_equivalent(combo("ctrl+shift+r")),
            Some((
                "r".into(),
                NSEventModifierFlags::Control | NSEventModifierFlags::Shift
            ))
        );
        assert_eq!(
            display_key_equivalent(combo("cmd+alt+left")),
            Some(("\u{F702}".into(), cmd | NSEventModifierFlags::Option))
        );
        assert_eq!(
            display_key_equivalent(combo("f11")),
            Some(("\u{F70E}".into(), NSEventModifierFlags::empty()))
        );
        assert_eq!(
            display_key_equivalent(combo("shift+f10")).unwrap().0,
            "\u{F70D}"
        );
        assert_eq!(display_key_equivalent(combo("cmd+enter")).unwrap().0, "\r");
        assert_eq!(display_key_equivalent(combo("hyper+a")), None);
        assert_eq!(display_key_equivalent(combo("menu")), None);
    }
}
