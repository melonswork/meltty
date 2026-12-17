//! Native menus (ADR 0008): the context menu and the menu bar as
//! `NSMenu`s built from the menu model.
//!
//! Items show their keys but do not act on them: a key goes through the
//! keybinding table and the overlays like any other. A context menu is a
//! `MelttyMenu`, which declines every key equivalent; the menu bar's
//! menus decline them while a terminal (winit) window has the keyboard,
//! except the standard keys that nothing in the table claims (cmd+q,
//! cmd+h, cmd+alt+h, cmd+,), which the menu answers as macOS apps do.
//! With another window in front (the About panel, a save panel) the bar
//! answers its keys, the standard editing keys (cut, copy, paste, select
//! all, undo, redo) go to that window's text field first, and Copy,
//! Paste, Select All, Close and Minimize go to that window.
//!
//! A context menu tracks the mouse in a nested run loop. It is shown from
//! the run loop (`performSelector:afterDelay:`), not from inside winit's
//! event handler, so winit keeps delivering events while it is open:
//! panes go on reading their programs' output and windows redraw. The
//! menu bar's menus are brought up to date as they open (and before
//! AppKit looks through them for a key) from the latest state the event
//! loop gave ([`update_menu_bar`]). Chosen items go to the event loop
//! through [`ON_CHOOSE`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use meltty_config::{Action, Keybindings, Platform};
use meltty_input::{Key, KeyCombo, Modifiers, NamedKey};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, ProtocolObject, Sel};
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventModifierFlags,
    NSMenu, NSMenuDelegate, NSMenuItem, NSView, NSWindow,
};
use objc2_foundation::{NSArray, NSObjectProtocol, NSPoint, NSString};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::menu::bar::{BarState, menu_bar};
use crate::menu::{Entry, Item, Keys, Menu, MenuChoice, MenuCommand, Role, Standard};
use crate::pane::PaneId;

/// Where chosen items go (the event loop).
static ON_CHOOSE: OnceLock<Box<dyn Fn(MenuChoice) + Send + Sync>> = OnceLock::new();

/// How long a context menu stays open in a scripted run
/// (`MELTTY_DEBUG_ACTIONS`), which has no one to close it.
const SCRIPTED_MENU_TIME: Duration = Duration::from_secs(3);

/// The class of winit's windows (meltty's terminal and settings windows).
const WINIT_WINDOW: &std::ffi::CStr = c"WinitWindow";

/// The commands of a menu's items, by tag (0: not an item of ours).
#[derive(Debug, Default)]
struct Tags {
    commands: HashMap<isize, MenuCommand>,
    last: isize,
}

impl Tags {
    /// A new tag for an item running `command`.
    fn add(&mut self, command: MenuCommand) -> isize {
        self.last = self.last.checked_add(1).unwrap_or(1);
        self.commands.insert(self.last, command);
        self.last
    }

    fn get(&self, tag: isize) -> Option<&MenuCommand> {
        self.commands.get(&tag)
    }

    /// Forget the tags of `menu`'s items and their submenus'.
    fn release(&mut self, menu: &NSMenu) {
        for item in menu.itemArray().iter() {
            self.commands.remove(&item.tag());
            if let Some(submenu) = item.submenu() {
                self.release(&submenu);
            }
        }
    }
}

/// A context menu about to be shown, or being shown.
struct Popup {
    menu: Retained<NSMenu>,
    view: Retained<NSView>,
    /// Where, in the view's (flipped) points.
    at: NSPoint,
    window: winit::window::WindowId,
    pane: PaneId,
    tags: Tags,
}

/// The menu bar: what it shows and the commands of its items.
struct Bar {
    keybindings: Keybindings,
    state: BarState,
    tags: Tags,
    /// The standard keys the bar answers itself ([`fallback_combo`]).
    fallbacks: Vec<(String, NSEventModifierFlags)>,
}

impl Bar {
    fn new(keybindings: Keybindings) -> Bar {
        let mut bar = Bar {
            keybindings: Keybindings::empty(),
            state: BarState::default(),
            tags: Tags::default(),
            fallbacks: Vec::new(),
        };
        bar.set_keys(keybindings);
        bar
    }

    fn set_keys(&mut self, keybindings: Keybindings) {
        self.fallbacks = [
            Action::Quit,
            Action::Hide,
            Action::HideOthers,
            Action::OpenSettings,
        ]
        .iter()
        .filter_map(|action| fallback_combo(&keybindings, action))
        .filter_map(display_key_equivalent)
        .collect();
        self.keybindings = keybindings;
    }

    /// The bar as the model builds it now.
    fn model(&self) -> Menu {
        let keys = Keys {
            keybindings: &self.keybindings,
            platform: Platform::MacOs,
        };
        menu_bar(&keys, &self.state)
    }
}

thread_local! {
    static POPUP: RefCell<Option<Popup>> = const { RefCell::new(None) };
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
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
    // SAFETY: NSMenu may be subclassed; `MelttyBarMenu` adds no ivars and
    // does not implement `Drop`.
    #[unsafe(super(NSMenu, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MelttyBarMenu"]
    struct MelttyBarMenu;

    impl MelttyBarMenu {
        /// The keys of a terminal window are its keybinding table's,
        /// apart from the standard keys nothing there claims; other
        /// windows (and none) use the bar's.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            let app = NSApplication::sharedApplication(self.mtm());
            let key_window = app.keyWindow();
            bar_takes_key(key_window.as_deref(), event)
                && ((key_window.is_some() && self.edit_in_panel(&app, event))
                    // SAFETY: NSMenu's own implementation, with the same
                    // event.
                    || unsafe { msg_send![super(self), performKeyEquivalent: event] })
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

    unsafe impl NSObjectProtocol for ItemTarget {}

    unsafe impl NSMenuDelegate for ItemTarget {
        /// A menu of the bar opens, or AppKit looks through it for a
        /// key: bring it up to date.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            refresh(self.mtm(), menu);
        }
    }

    impl ItemTarget {
        #[unsafe(method(melttyContextItem:))]
        fn context_item(&self, sender: Option<&NSMenuItem>) {
            let Some(tag) = sender.map(|item| item.tag()) else {
                return;
            };
            let choice = POPUP.with_borrow(|popup| {
                let popup = popup.as_ref()?;
                Some(MenuChoice::Context {
                    window: popup.window,
                    pane: popup.pane,
                    command: popup.tags.get(tag)?.clone(),
                })
            });
            if let (Some(choice), Some(on_choose)) = (choice, ON_CHOOSE.get()) {
                on_choose(choice);
            }
        }

        #[unsafe(method(melttyBarItem:))]
        fn bar_item(&self, sender: Option<&NSMenuItem>) {
            let Some(item) = sender else {
                return;
            };
            let command = BAR.with_borrow(|bar| bar.as_ref()?.tags.get(item.tag()).cloned());
            let Some(command) = command else {
                return;
            };
            let app = NSApplication::sharedApplication(self.mtm());
            if let Some(action) = responder_action(&command)
                && app.keyWindow().is_some_and(|w| !is_winit_window(&w))
            {
                // SAFETY: a standard responder action, which takes the
                // sender, sent along the responder chain.
                unsafe { app.sendAction_to_from(action, None, Some(item)) };
                return;
            }
            if let Some(on_choose) = ON_CHOOSE.get() {
                on_choose(MenuChoice::Bar(command));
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

    /// The one target (and delegate) of every item and menu (both hold
    /// it weakly).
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

impl MelttyBarMenu {
    /// The menu bar (`self` is its top menu) sends a standard editing key
    /// to the key window's text field, a panel's: whether one took it.
    /// The field edits with the standard keys whatever the items show
    /// (cmd+z is Undo Close's).
    fn edit_in_panel(&self, app: &NSApplication, event: &NSEvent) -> bool {
        let top = app
            .mainMenu()
            .is_some_and(|m| std::ptr::eq(&*m, self.as_super()));
        match editing_action(event) {
            // SAFETY: a standard responder action, which takes the
            // sender, sent along the key window's responder chain.
            Some(action) if top => unsafe { app.sendAction_to_from(action, None, Some(self)) },
            _ => false,
        }
    }

    fn new(mtm: MainThreadMarker, title: &str) -> Retained<MelttyBarMenu> {
        let this = MelttyBarMenu::alloc(mtm).set_ivars(());
        // SAFETY: `initWithTitle:` is NSMenu's designated initializer.
        unsafe { msg_send![super(this), initWithTitle: &*NSString::from_str(title)] }
    }
}

/// Whether `window` is one of winit's (a terminal or the settings
/// window), which take their keys from the keybinding table.
pub fn is_winit_window(window: &NSWindow) -> bool {
    AnyClass::get(WINIT_WINDOW).is_some_and(|class| window.isKindOfClass(class))
}

/// Whether the menu bar answers the key `event` while `key_window` has
/// the keyboard. Not while a terminal window does, whose keys are the
/// keybinding table's (each runs once, not again as the item it shows
/// on), apart from the standard keys nothing there claims; with another
/// window in front (a panel) or none, the bar answers its keys.
pub fn bar_takes_key(key_window: Option<&NSWindow>, event: &NSEvent) -> bool {
    !key_window.is_some_and(is_winit_window) || is_fallback(event)
}

/// Whether `event` is one of the standard keys the bar answers itself.
fn is_fallback(event: &NSEvent) -> bool {
    let Some(key) = event.charactersIgnoringModifiers() else {
        return false;
    };
    let key = key.to_string().to_lowercase();
    let mods = event.modifierFlags()
        & (NSEventModifierFlags::Command
            | NSEventModifierFlags::Shift
            | NSEventModifierFlags::Option
            | NSEventModifierFlags::Control);
    BAR.with_borrow(|bar| {
        bar.as_ref()
            .is_some_and(|bar| bar.fallbacks.iter().any(|f| f.0 == key && f.1 == mods))
    })
}

/// The standard text editing action of the key `event` (cmd+x, cmd+c,
/// cmd+v, cmd+a, cmd+z, cmd+shift+z), which the menu bar sends to a
/// panel's text field (the file name of Save Image As…) before looking
/// at its items: none of them has Cut or Redo, and cmd+z shows on Undo
/// Close.
pub fn editing_action(event: &NSEvent) -> Option<Sel> {
    let key = event
        .charactersIgnoringModifiers()?
        .to_string()
        .to_lowercase();
    let mods = event.modifierFlags()
        & (NSEventModifierFlags::Command
            | NSEventModifierFlags::Shift
            | NSEventModifierFlags::Option
            | NSEventModifierFlags::Control);
    let cmd = NSEventModifierFlags::Command;
    let cmd_shift = cmd | NSEventModifierFlags::Shift;
    Some(match key.as_str() {
        "x" if mods == cmd => sel!(cut:),
        "c" if mods == cmd => sel!(copy:),
        "v" if mods == cmd => sel!(paste:),
        "a" if mods == cmd => sel!(selectAll:),
        "z" if mods == cmd => sel!(undo:),
        "z" if mods == cmd_shift => sel!(redo:),
        _ => return None,
    })
}

/// What a menu bar item does in a window that is not meltty's own (a
/// panel): the standard action of the window or its text field.
fn responder_action(command: &MenuCommand) -> Option<Sel> {
    let MenuCommand::Action(action) = command else {
        return None;
    };
    Some(match action {
        Action::Copy => sel!(copy:),
        Action::Paste => sel!(paste:),
        Action::SelectAll => sel!(selectAll:),
        Action::ClosePane | Action::CloseTab | Action::CloseWindow => sel!(performClose:),
        Action::Minimize => sel!(performMiniaturize:),
        _ => return None,
    })
}

/// Send what is chosen in native menus to `on_choose`. Call once, before
/// any menu shows; later calls do nothing.
pub fn on_menu_choice(on_choose: Box<dyn Fn(MenuChoice) + Send + Sync>) {
    let _ = ON_CHOOSE.set(on_choose);
}

/// The system draws menus (an `NSMenu`), unless `MELTTY_DRAWN_MENU=1`
/// asks for the ones meltty draws (for scripted checks: the context menu
/// and the title row's menu button, as on Linux).
pub fn native_menus() -> bool {
    static NATIVE: OnceLock<bool> = OnceLock::new();
    *NATIVE.get_or_init(|| {
        std::env::var_os("MELTTY_DRAWN_MENU").is_none_or(|v| v.is_empty() || v == "0")
    })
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
    let mut tags = Tags::default();
    let ns_menu = Builder::context(mtm, &mut tags).menu("", menu);
    let scale = window.scale_factor();
    let at = NSPoint::new(f64::from(at.0) / scale, f64::from(at.1) / scale);
    POPUP.set(Some(Popup {
        menu: ns_menu,
        view,
        at,
        window: window.id(),
        pane,
        tags,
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

/// `menu` as a context menu's `NSMenu`, and the command of each item by
/// its tag.
pub fn build_context_menu(
    mtm: MainThreadMarker,
    menu: &Menu,
) -> (Retained<NSMenu>, impl Fn(isize) -> Option<MenuCommand>) {
    let mut tags = Tags::default();
    let ns_menu = Builder::context(mtm, &mut tags).menu("", menu);
    (ns_menu, move |tag| tags.get(tag).cloned())
}

/// Make the application's menu bar from the menu model, with the keys
/// of `keybindings`: every action in a menu, the system's About,
/// Services, window list and Help search. Call on the main thread once
/// the application has launched (from the first `NewEvents`).
pub fn install_menu_bar(keybindings: &Keybindings) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let main = BAR.with_borrow_mut(|slot| {
        let bar = slot.insert(Bar::new(keybindings.clone()));
        let model = bar.model();
        Builder::bar(mtm, &mut bar.tags, &bar.keybindings).menu("", &model)
    });
    NSApplication::sharedApplication(mtm).setMainMenu(Some(&main));
}

/// The menu bar's keys come from `keybindings` from now on.
pub fn set_menu_keys(keybindings: &Keybindings) {
    BAR.with_borrow_mut(|bar| {
        if let Some(bar) = bar
            && bar.keybindings != *keybindings
        {
            bar.set_keys(keybindings.clone());
        }
    });
}

/// The menu bar shows `state` (the window in front) from now on: the
/// menus catch up as they open. `state` is only asked for where there is
/// a menu bar.
pub fn update_menu_bar(state: impl FnOnce() -> BarState) {
    BAR.with_borrow_mut(|bar| {
        if let Some(bar) = bar {
            let state = state();
            if bar.state != state {
                bar.state = state;
            }
        }
    });
}

/// Choose the menu bar item at `path` (titles from the bar down, such as
/// `["Pane", "Broadcast Input"]`) as a click would (for scripted checks):
/// a disabled item does nothing. `Some(false)` when there is no such
/// item, `None` where there is no native menu bar.
pub fn choose_menu_bar_item(path: &[&str]) -> Option<bool> {
    let mtm = MainThreadMarker::new()?;
    let mut menu = NSApplication::sharedApplication(mtm).mainMenu()?;
    let Some((last, parents)) = path.split_last() else {
        return Some(false);
    };
    let find = |menu: &NSMenu, title: &str| {
        refresh(mtm, menu);
        let titles: Vec<String> = menu
            .itemArray()
            .iter()
            .map(|i| i.title().to_string())
            .collect();
        let found = titles.iter().position(|t| t == title);
        if found.is_none() {
            log::debug!("menu bar: {:?} has {titles:?}", menu.title().to_string());
        }
        found
    };
    for title in parents {
        let Some(submenu) =
            find(&menu, title).and_then(|i| menu.itemArray().objectAtIndex(i).submenu())
        else {
            return Some(false);
        };
        menu = submenu;
    }
    let Some(index) = find(&menu, last) else {
        return Some(false);
    };
    let item = menu.itemArray().objectAtIndex(index);
    log::info!(
        "menu bar: {} (enabled: {}, checked: {})",
        path.join(" ▸ "),
        item.isEnabled(),
        item.state() == NSControlStateValueOn
    );
    // A click does nothing on a disabled item (AppKit would carry it
    // out all the same).
    if item.isEnabled() {
        menu.performActionForItemAtIndex(isize::try_from(index).ok()?);
    }
    Some(true)
}

/// Bring `menu`, a menu of the bar, up to date: the items' titles, keys,
/// check marks and whether they can be chosen, and the items themselves
/// where they come and go (Go to Tab, Terminal State).
fn refresh(mtm: MainThreadMarker, menu: &NSMenu) {
    BAR.with_borrow_mut(|bar| {
        let Some(bar) = bar else {
            return;
        };
        let model = bar.model();
        let title = menu.title().to_string();
        let Some(items) = find_submenu(&model, &title) else {
            return;
        };
        if same_items(menu, items, &bar.tags) {
            for (i, item) in items.items.iter().enumerate() {
                if let Item::Entry(entry) = item
                    && !matches!(entry.command, MenuCommand::Standard(_))
                {
                    let ns_item = menu.itemArray().objectAtIndex(i);
                    show_entry(&ns_item, entry, bar_combo(&bar.keybindings, entry));
                }
            }
        } else {
            bar.tags.release(menu);
            menu.removeAllItems();
            let mut builder = Builder::bar(mtm, &mut bar.tags, &bar.keybindings);
            builder.add_items(menu, &items.items);
        }
        drop_repeated_extras(menu, items.items.len());
    });
}

/// Remove the repeats among the items AppKit added after the first
/// `ours` of `menu`. AppKit adds AutoFill, Start Dictation… and Emoji &
/// Symbols to the Edit menu, but more than once when the menu bar is not
/// its own nib's (on setting it, then as windows open).
fn drop_repeated_extras(menu: &NSMenu, ours: usize) {
    let mut seen: Vec<(String, Option<Sel>)> = Vec::new();
    let mut i = ours;
    let mut last_was_line = false;
    while let Ok(at) = isize::try_from(i)
        && at < menu.numberOfItems()
    {
        let Some(item) = menu.itemAtIndex(at) else {
            break;
        };
        let line = item.isSeparatorItem();
        let key = (item.title().to_string(), item.action());
        let repeated = if line {
            last_was_line
        } else {
            seen.contains(&key)
        };
        if repeated {
            menu.removeItemAtIndex(at);
            continue;
        }
        if !line {
            seen.push(key);
        }
        last_was_line = line;
        i += 1;
    }
}

/// The items of the submenu titled `title` anywhere in `menu`.
fn find_submenu<'a>(menu: &'a Menu, title: &str) -> Option<&'a Menu> {
    menu.items.iter().find_map(|item| match item {
        Item::Submenu(submenu) if submenu.title == title => Some(&submenu.menu),
        Item::Submenu(submenu) => find_submenu(&submenu.menu, title),
        _ => None,
    })
}

/// Whether the first items of `ns_menu` are `menu`'s (AppKit may add its
/// own after them: the window list, Emoji & Symbols).
fn same_items(ns_menu: &NSMenu, menu: &Menu, tags: &Tags) -> bool {
    let ns_items = ns_menu.itemArray();
    ns_items.count() >= menu.items.len()
        && menu.items.iter().enumerate().all(|(i, item)| {
            let ns = ns_items.objectAtIndex(i);
            match item {
                Item::Separator => ns.isSeparatorItem(),
                Item::Header(text) => ns.title().to_string() == *text,
                Item::Entry(entry) => tags.get(ns.tag()) == Some(&entry.command),
                Item::Submenu(submenu) => {
                    ns.submenu().is_some() && ns.title().to_string() == submenu.title
                }
            }
        })
}

/// The key a menu bar item shows: its action's, else the standard key
/// the bar answers itself ([`fallback_combo`]).
fn bar_combo(keybindings: &Keybindings, entry: &Entry) -> Option<KeyCombo> {
    entry.combo.or_else(|| match &entry.command {
        MenuCommand::Action(action) => fallback_combo(keybindings, action),
        _ => None,
    })
}

/// The standard key of the item for `action` (cmd+q, cmd+h, cmd+alt+h,
/// cmd+,) when `keybindings` gives the action no key and neither binds
/// nor unbinds that combo, so the menu still quits and hides without
/// inherited defaults (`keybindings_inherit_defaults = false`).
fn fallback_combo(keybindings: &Keybindings, action: &Action) -> Option<KeyCombo> {
    if keybindings.combos_for(action).next().is_some() {
        return None;
    }
    let combo: KeyCombo = match action {
        Action::Hide => "cmd+h",
        Action::HideOthers => "cmd+alt+h",
        Action::Quit => "cmd+q",
        Action::OpenSettings => "cmd+,",
        _ => return None,
    }
    .parse()
    .ok()?;
    let free = keybindings.get(&combo).is_none() && !keybindings.is_unbound(&combo);
    free.then_some(combo)
}

/// Makes `NSMenu`s of the menu model.
struct Builder<'a> {
    mtm: MainThreadMarker,
    target: Retained<ItemTarget>,
    tags: &'a mut Tags,
    /// The menu bar's keybindings; `None` for a context menu.
    bar: Option<&'a Keybindings>,
}

impl<'a> Builder<'a> {
    fn context(mtm: MainThreadMarker, tags: &'a mut Tags) -> Builder<'a> {
        Builder {
            mtm,
            target: ItemTarget::shared(mtm),
            tags,
            bar: None,
        }
    }

    fn bar(mtm: MainThreadMarker, tags: &'a mut Tags, keybindings: &'a Keybindings) -> Builder<'a> {
        Builder {
            mtm,
            target: ItemTarget::shared(mtm),
            tags,
            bar: Some(keybindings),
        }
    }

    /// `menu` as an `NSMenu` titled `title`.
    fn menu(&mut self, title: &str, menu: &Menu) -> Retained<NSMenu> {
        let ns_menu: Retained<NSMenu> = if self.bar.is_some() {
            let ns_menu = MelttyBarMenu::new(self.mtm, title);
            ns_menu.setDelegate(Some(ProtocolObject::from_ref(&*self.target)));
            Retained::into_super(ns_menu)
        } else {
            Retained::into_super(MelttyMenu::new(self.mtm, title))
        };
        ns_menu.setAutoenablesItems(false);
        self.add_items(&ns_menu, &menu.items);
        ns_menu
    }

    fn add_items(&mut self, ns_menu: &NSMenu, items: &[Item]) {
        for item in items {
            let ns_item = match item {
                Item::Separator => NSMenuItem::separatorItem(self.mtm),
                Item::Header(text) => header_item(self.mtm, text),
                Item::Entry(entry) => self.entry(entry),
                Item::Submenu(submenu) => {
                    let ns_item = plain_item(self.mtm, &submenu.title, None);
                    let child = self.menu(&submenu.title, &submenu.menu);
                    let app = NSApplication::sharedApplication(self.mtm);
                    match submenu.role {
                        Some(Role::Window) => app.setWindowsMenu(Some(&child)),
                        Some(Role::Help) => app.setHelpMenu(Some(&child)),
                        Some(Role::App) | None => {}
                    }
                    ns_item.setSubmenu(Some(&child));
                    ns_item
                }
            };
            ns_menu.addItem(&ns_item);
        }
    }

    fn entry(&mut self, entry: &Entry) -> Retained<NSMenuItem> {
        if let MenuCommand::Standard(standard) = entry.command {
            let ns_item = self.standard(&entry.title, standard);
            ns_item.setTag(self.tags.add(entry.command.clone()));
            return ns_item;
        }
        let (action, combo) = match self.bar {
            Some(keybindings) => (sel!(melttyBarItem:), bar_combo(keybindings, entry)),
            None => (sel!(melttyContextItem:), entry.combo),
        };
        let ns_item = plain_item(self.mtm, &entry.title, Some(action));
        // SAFETY: `action` is a method of `ItemTarget` taking the sender,
        // and the target outlives the menus (a thread-local).
        unsafe { ns_item.setTarget(Some(&self.target)) };
        ns_item.setTag(self.tags.add(entry.command.clone()));
        show_entry(&ns_item, entry, combo);
        ns_item
    }

    /// An item AppKit carries out (macOS's own About, Services…).
    fn standard(&mut self, title: &str, standard: Standard) -> Retained<NSMenuItem> {
        let action = match standard {
            Standard::About => sel!(orderFrontStandardAboutPanel:),
            Standard::ShowAll => sel!(unhideAllApplications:),
            Standard::ZoomWindow => sel!(performZoom:),
            Standard::BringAllToFront => sel!(arrangeInFront:),
            Standard::Services => {
                let item = plain_item(self.mtm, title, None);
                let services =
                    NSMenu::initWithTitle(NSMenu::alloc(self.mtm), &NSString::from_str(title));
                NSApplication::sharedApplication(self.mtm).setServicesMenu(Some(&services));
                item.setSubmenu(Some(&services));
                return item;
            }
        };
        // Sent along the responder chain (to the key window, then the
        // application).
        plain_item(self.mtm, title, Some(action))
    }
}

/// An item titled `title` that sends `action` (to its target, or along
/// the responder chain).
fn plain_item(mtm: MainThreadMarker, title: &str, action: Option<Sel>) -> Retained<NSMenuItem> {
    // SAFETY: the actions given are methods of the item's target or
    // standard responder actions, all taking the sender.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(""),
        )
    }
}

/// Show `entry` on `ns_item`: its title, `combo` as the key equivalent,
/// its check mark and whether it can be chosen.
fn show_entry(ns_item: &NSMenuItem, entry: &Entry, combo: Option<KeyCombo>) {
    let (key, mask) = combo
        .and_then(display_key_equivalent)
        .unwrap_or_else(|| (String::new(), NSEventModifierFlags::empty()));
    if ns_item.title().to_string() != entry.title {
        ns_item.setTitle(&NSString::from_str(&entry.title));
    }
    ns_item.setKeyEquivalent(&NSString::from_str(&key));
    ns_item.setKeyEquivalentModifierMask(mask);
    ns_item.setEnabled(entry.enabled);
    ns_item.setState(if entry.checked == Some(true) {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

/// A disabled line naming what a menu is about: a section header where
/// AppKit has them (macOS 14 and later), else a disabled item.
fn header_item(mtm: MainThreadMarker, text: &str) -> Retained<NSMenuItem> {
    // SAFETY: `respondsToSelector:` asks the class whether it has the
    // class method.
    let has_headers: bool = unsafe {
        msg_send![
            NSMenuItem::class(),
            respondsToSelector: sel!(sectionHeaderWithTitle:)
        ]
    };
    let header = if has_headers {
        NSMenuItem::sectionHeaderWithTitle(&NSString::from_str(text), mtm)
    } else {
        plain_item(mtm, text, None)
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
        let hyper = KeyCombo::new(Key::Char('a'), Modifiers::HYPER);
        assert_eq!(display_key_equivalent(hyper), None);
        assert_eq!(display_key_equivalent(combo("menu")), None);
    }

    /// The key the bar's item for `action` shows.
    fn shown(table: &Keybindings, action: Action) -> Option<(String, NSEventModifierFlags)> {
        let keys = Keys {
            keybindings: table,
            platform: Platform::MacOs,
        };
        bar_combo(table, &keys.entry(action)).and_then(display_key_equivalent)
    }

    #[test]
    fn menu_items_take_their_keys_from_the_keybindings() {
        let mut table = Keybindings::defaults(Platform::MacOs);
        let cmd = NSEventModifierFlags::Command;
        assert_eq!(shown(&table, Action::Quit), Some(("q".into(), cmd)));
        assert_eq!(shown(&table, Action::Hide), Some(("h".into(), cmd)));
        assert_eq!(
            shown(&table, Action::HideOthers),
            Some(("h".into(), cmd | NSEventModifierFlags::Option))
        );
        assert_eq!(shown(&table, Action::OpenSettings), Some((",".into(), cmd)));
        assert_eq!(shown(&table, Action::NewTab), Some(("t".into(), cmd)));
        // The table's keys are the table's to run: none for the bar.
        assert!(Bar::new(table.clone()).fallbacks.is_empty());
        // Unbound: the menu leaves cmd+q to the keybinding table.
        table.unbind("cmd+q".parse().unwrap());
        assert_eq!(shown(&table, Action::Quit), None);
        // Rebound.
        table.bind("cmd+shift+q".parse().unwrap(), Action::Quit);
        assert_eq!(
            shown(&table, Action::Quit),
            Some(("q".into(), cmd | NSEventModifierFlags::Shift))
        );
    }

    #[test]
    fn menu_items_keep_their_keys_without_inherited_defaults() {
        let mut table = Keybindings::empty();
        let cmd = NSEventModifierFlags::Command;
        assert_eq!(shown(&table, Action::Quit), Some(("q".into(), cmd)));
        assert_eq!(shown(&table, Action::Hide), Some(("h".into(), cmd)));
        assert_eq!(
            shown(&table, Action::HideOthers),
            Some(("h".into(), cmd | NSEventModifierFlags::Option))
        );
        assert_eq!(shown(&table, Action::NewTab), None);
        // Those keys are the bar's to answer.
        assert_eq!(Bar::new(table.clone()).fallbacks.len(), 4);
        // A combo the table binds to something else or unbinds is not
        // the menu's.
        table.bind("cmd+h".parse().unwrap(), Action::SplitRight);
        assert_eq!(shown(&table, Action::Hide), None);
        table.unbind("cmd+q".parse().unwrap());
        assert_eq!(shown(&table, Action::Quit), None);
        assert_eq!(Bar::new(table.clone()).fallbacks.len(), 2);
        // A combo bound to the action wins over the standard one.
        table.bind("cmd+shift+h".parse().unwrap(), Action::HideOthers);
        assert_eq!(
            shown(&table, Action::HideOthers),
            Some(("h".into(), cmd | NSEventModifierFlags::Shift))
        );
    }
}
