//! macOS: Option as Alt, transparent and unified title bars, `open`, the
//! Dock tile, running from the app bundle.

mod dock;
mod titlebar;

pub use dock::Dock;
pub use titlebar::TitleButtons;

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use meltty_config::schema::{Decorations, OptionAsAlt as ConfigOptionAsAlt};
use meltty_config::{Appearance, Config};
use objc2::MainThreadMarker;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSWindow, NSWindowStyleMask};
use objc2_foundation::{
    NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString, NSUserDefaults, ns_string,
};
use winit::event::Modifiers;
use winit::event_loop::EventLoopBuilder;
use winit::keyboard::{ModifiersKeyState, ModifiersState};
use winit::platform::macos::{
    EventLoopBuilderExtMacOS, OptionAsAlt, WindowAttributesExtMacOS, WindowExtMacOS,
};
use winit::window::{Window, WindowAttributes};

use crate::input::keyboard::RawKey;
use crate::layout::TitleBar;

/// The user default that makes holding a letter key show the accent
/// menu instead of repeating the key.
const PRESS_AND_HOLD: &str = "ApplePressAndHoldEnabled";

/// Defaults for this process, set before the event loop starts: press and
/// hold off, so a held key repeats (vim's `j`, less's `e`) instead of
/// showing the accent menu, as in kitty and iTerm2. winit hands every
/// key down to the input method, repeats included, and with press and
/// hold on the input method keeps the repeats to itself.
///
/// They go to the registration domain, which only this process sees and
/// which is forgotten when it ends; nothing is written to the user's
/// defaults, and the user's own setting wins
/// (`defaults write dev.meltty.meltty ApplePressAndHoldEnabled -bool
/// true` brings the accent menu back). Option's characters, dead keys
/// and input methods do not depend on it.
fn register_defaults() {
    let off = NSNumber::new_bool(false);
    let off: &AnyObject = &off;
    let defaults = NSDictionary::<NSString, AnyObject>::from_slices(
        &[&*NSString::from_str(PRESS_AND_HOLD)],
        &[off],
    );
    // SAFETY: the dictionary maps strings to property list objects (a
    // number), which is what registerDefaults: takes.
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
}

/// Event loop settings, and this process's defaults
/// (`register_defaults`). `background`: do not activate the app when
/// it starts (scripted debug runs leave the keyboard focus where it is).
pub fn event_loop<T>(builder: &mut EventLoopBuilder<T>, background: bool) {
    register_defaults();
    if background {
        builder.with_activate_ignoring_other_apps(false);
    }
}

/// The error to report when the event loop cannot start: winit's.
pub fn event_loop_error(error: winit::error::EventLoopError) -> anyhow::Error {
    error.into()
}

/// Metal always draws: nothing to start again (see Linux's).
pub fn restart_if_no_gpu(_error: &anyhow::Error) {}

/// Window attributes for the configuration.
pub fn window_attributes(attributes: WindowAttributes, config: &Config) -> WindowAttributes {
    let attributes = attributes.with_option_as_alt(option_as_alt(config));
    match config.window.decorations {
        Decorations::Transparent | Decorations::Unified => attributes
            .with_titlebar_transparent(true)
            .with_title_hidden(true)
            .with_fullsize_content_view(true),
        Decorations::Full | Decorations::None => attributes,
    }
}

/// Window attributes of the settings window: a standard window, Option
/// composing characters in its text fields as everywhere on macOS.
pub fn settings_window_attributes(attributes: WindowAttributes) -> WindowAttributes {
    attributes
}

/// Nothing to add for the first window: macOS has no startup tokens.
pub fn startup_token(
    attributes: WindowAttributes,
    _event_loop: &winit::event_loop::ActiveEventLoop,
) -> WindowAttributes {
    attributes
}

/// Bring `window` to the front with the keyboard focus, out of the Dock
/// when it is minimized.
pub fn focus_window(window: &Window) {
    let Some(ns) = titlebar::ns_window(window).filter(|ns| ns.isMiniaturized()) else {
        window.focus_window();
        return;
    };
    // winit's `focus_window` does nothing for a minimized window, which
    // stays minimized while it comes out of the Dock.
    super::show_application();
    ns.deminiaturize(None);
    ns.makeKeyAndOrderFront(None);
}

/// Undecorated windows keep their resize edges.
pub const UNDECORATED_EDGE_RESIZE: bool = false;

/// The title bar of windows opened with `config`: transparent ones and
/// unified rows are over the content (and as high as the system's).
pub fn title_bar(config: &Config) -> TitleBar {
    match config.window.decorations {
        Decorations::Transparent => TitleBar::Transparent(titlebar_height()),
        Decorations::Unified => TitleBar::Unified(titlebar_height()),
        Decorations::Full | Decorations::None => TitleBar::Native,
    }
}

/// Whether the system draws a title bar and border for `decorations`:
/// all but `none` (transparent and unified ones are the system's too).
pub fn system_decorations(decorations: Decorations) -> bool {
    decorations != Decorations::None
}

/// The title bar a window with `current` has after the configuration
/// asked for `target` (`redecorated`: winit has just switched the
/// system's decorations on or off, which leaves a plain title bar or
/// none). Transparent and unified title bars are one window style and
/// switch at once; to or from a plain title bar the style is set when
/// the window opens, so it applies to new windows.
pub fn switched_title_bar(current: TitleBar, target: TitleBar, redecorated: bool) -> TitleBar {
    let over_content = |t: TitleBar| matches!(t, TitleBar::Transparent(_) | TitleBar::Unified(_));
    if redecorated {
        TitleBar::Native
    } else if over_content(current) == over_content(target) {
        target
    } else {
        current
    }
}

/// The system draws the window buttons of a unified row (the traffic
/// lights); meltty does not.
pub const DRAWS_WINDOW_BUTTONS: bool = false;

/// A Control-click opens the context menu, as everywhere on macOS (a
/// program that reports the mouse gets it instead).
pub const CONTROL_CLICK_OPENS_MENU: bool = true;

/// The application has a menu bar to keep up to date
/// ([`update_menu_bar`](super::update_menu_bar)).
pub const MENU_BAR: bool = true;

/// The longest time between the clicks of a double click, as set in the
/// system settings.
pub fn double_click_interval() -> Duration {
    Duration::try_from_secs_f64(NSEvent::doubleClickInterval())
        .unwrap_or(Duration::from_millis(500))
}

/// Double-clicking a title bar does what the system settings say
/// (Desktop & Dock: zoom, which is the default, minimise or nothing).
pub fn title_double_click(window: &Window) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let action = defaults
        .stringForKey(ns_string!("AppleActionOnDoubleClick"))
        .map(|s| s.to_string());
    let legacy_minimize = defaults.boolForKey(ns_string!("AppleMiniaturizeOnDoubleClick"));
    match double_click_action(action.as_deref(), legacy_minimize) {
        TitleClick::Zoom => {
            if let Some(ns) = titlebar::ns_window(window) {
                ns.zoom(None);
            }
        }
        TitleClick::Minimize => window.set_minimized(true),
        TitleClick::Nothing => {}
    }
}

/// What a double click on the title bar does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitleClick {
    Zoom,
    Minimize,
    Nothing,
}

/// The double click action for the `AppleActionOnDoubleClick` setting
/// (`Maximize`, `Fill`, `Minimize`, `None`), or without it the older
/// `AppleMiniaturizeOnDoubleClick` switch. "Fill" (macOS 15) has no
/// public API; zooming comes closest.
fn double_click_action(action: Option<&str>, legacy_minimize: bool) -> TitleClick {
    match action {
        Some("Minimize") => TitleClick::Minimize,
        Some("None") => TitleClick::Nothing,
        Some(_) => TitleClick::Zoom,
        None if legacy_minimize => TitleClick::Minimize,
        None => TitleClick::Zoom,
    }
}

/// Height of the system's title bar in logical points, as AppKit lays it
/// out (28 until macOS 15, 32 from macOS 26 on).
pub fn titlebar_height() -> f32 {
    const FALLBACK: f32 = 28.0;
    let Some(mtm) = MainThreadMarker::new() else {
        return FALLBACK;
    };
    let content = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 300.0));
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    let frame = NSWindow::frameRectForContentRect_styleMask(content, style, mtm);
    let height = (frame.size.height - content.size.height) as f32;
    if (1.0..=200.0).contains(&height) {
        height
    } else {
        FALLBACK
    }
}

/// Apply settings that can change while the window is open.
pub fn configure_window(window: &Window, config: &Config) {
    window.set_option_as_alt(option_as_alt(config));
}

fn option_as_alt(config: &Config) -> OptionAsAlt {
    match config.macos.option_as_alt {
        ConfigOptionAsAlt::None => OptionAsAlt::None,
        ConfigOptionAsAlt::Left => OptionAsAlt::OnlyLeft,
        ConfigOptionAsAlt::Right => OptionAsAlt::OnlyRight,
        ConfigOptionAsAlt::Both => OptionAsAlt::Both,
    }
}

/// Whether the Option key held in `modifiers` acts as Alt. When it does
/// not, the character it composed is in the key's text and the Alt bit
/// must be cleared before encoding.
pub fn alt_is_alt(config: &Config, modifiers: &Modifiers) -> bool {
    let setting = config.macos.option_as_alt;
    let left = modifiers.lalt_state() == ModifiersKeyState::Pressed;
    let right = modifiers.ralt_state() == ModifiersKeyState::Pressed;
    if !left && !right {
        // Sides unknown: only "both" is certain.
        return setting == ConfigOptionAsAlt::Both;
    }
    (left && setting.left()) || (right && setting.right())
}

/// Lock states of a key event: Caps Lock as AppKit reports it (macOS
/// keypads have no Num Lock).
pub fn lock_modifiers(_raw: &RawKey<'_>, _modifiers: ModifiersState) -> meltty_input::Modifiers {
    let mut locks = meltty_input::Modifiers::empty();
    let flags = NSEvent::modifierFlags_class();
    locks.set(
        meltty_input::Modifiers::CAPS_LOCK,
        flags.contains(NSEventModifierFlags::CapsLock),
    );
    locks
}

/// Whether a process name is the `login(1)` that starts login shells
/// (seen for a moment while it starts the shell), not a program to name.
pub fn is_session_helper(name: &str) -> bool {
    name == "login"
}

/// The system appearance on macOS comes from winit (`system_theme` and
/// `ThemeChanged`); there is nothing to watch.
pub struct AppearanceWatcher;

impl AppearanceWatcher {
    /// A watcher that never reports.
    pub fn spawn(_on_change: impl Fn(Appearance) + Send + 'static) -> AppearanceWatcher {
        AppearanceWatcher
    }

    /// Always `None`: winit knows.
    pub fn initial(&self, _wait: Duration) -> Option<Appearance> {
        None
    }
}

/// The directory for files meltty can recreate: `~/Library/Caches/meltty`.
pub fn cache_dir() -> Option<PathBuf> {
    Some(meltty_config::path::home_dir()?.join("Library/Caches/meltty"))
}

/// The directory for state kept between runs (the session):
/// `~/Library/Application Support/meltty`.
pub fn state_dir() -> Option<PathBuf> {
    Some(meltty_config::path::home_dir()?.join("Library/Application Support/meltty"))
}

/// Shells too old for meltty's bash integration: Apple's bash 3.2 does
/// not read `ENV` in POSIX mode.
pub const OLD_BASH: &[&str] = &["/bin/bash"];

/// Open `path` in the default text editor.
pub fn open_in_editor(path: &Path) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("open").arg("-t").arg(path))
}

/// Open a web or mail `url` in the default browser or mail program.
pub fn open_url(url: &str) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("open").arg("--").arg(url))
}

/// Open `path` with its default application.
pub fn open_path(path: &Path) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("open").arg("--").arg(path))
}

/// Show `path` selected in the Finder.
pub fn reveal_path(path: &Path) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("open").arg("-R").arg("--").arg(path))
}

/// Started through a link to the binary of an app bundle (the
/// `~/.local/bin/meltty` that `mise run install` makes, to
/// `meltty.app/Contents/MacOS/meltty`), run that binary by its own path
/// instead: macOS finds a program's bundle, which gives it its name and
/// icon in the Dock and the identity notifications need, from the path it
/// was started by, without resolving links. Returns when there is nothing
/// to do, or when that fails (logged).
pub fn run_from_bundle() {
    let Some(binary) = std::env::current_exe()
        .ok()
        .and_then(|exe| bundle_binary(&exe))
    else {
        return;
    };
    log::debug!(
        "running {} by its own path, in its app bundle",
        binary.display()
    );
    let error = Command::new(&binary)
        .args(std::env::args_os().skip(1))
        .exec();
    log::warn!(
        "cannot run {}: {error}; going on outside the app bundle",
        binary.display()
    );
}

/// The binary of an app bundle that `exe`, a path outside a bundle, leads
/// to through links; `None` when `exe` is in a bundle already (macOS then
/// finds it) or does not lead into one.
fn bundle_binary(exe: &Path) -> Option<PathBuf> {
    let in_bundle = |path: &Path| {
        let macos = path.parent();
        let contents = macos.and_then(Path::parent);
        let app = contents.and_then(Path::parent);
        macos.and_then(Path::file_name) == Some("MacOS".as_ref())
            && contents.and_then(Path::file_name) == Some("Contents".as_ref())
            && app.and_then(Path::extension) == Some("app".as_ref())
    };
    if in_bundle(exe) {
        return None;
    }
    let real = exe.canonicalize().ok()?;
    in_bundle(&real).then_some(real)
}

/// The primary selection: macOS has none, so it is not kept.
pub fn set_primary_selection(_clipboard: &mut arboard::Clipboard, _text: &str) {}

/// Put an image on the general pasteboard as PNG. Returns whether it
/// worked.
pub fn set_clipboard_image(
    _clipboard: &mut arboard::Clipboard,
    _size: (u32, u32),
    _rgba: &[u8],
    png: &[u8],
) -> bool {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG};
    use objc2_foundation::NSData;

    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    // SAFETY: an AppKit pasteboard type constant, valid for the life of
    // the process.
    let png_type = unsafe { NSPasteboardTypePNG };
    board.setData_forType(Some(&NSData::with_bytes(png)), png_type)
}

/// Save Image As…: a save panel as a sheet on `window`, `name` filled
/// in; `png` is written where the user chooses. Returns at once, with
/// no notice to show.
pub fn save_image_as(window: &Window, name: &str, png: Vec<u8>) -> Option<String> {
    use block2::RcBlock;
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSSavePanel, NSView};
    use objc2_foundation::NSString;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let mtm = MainThreadMarker::new()?;
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanCreateDirectories(true);
    let chosen = panel.clone();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        if response != NSModalResponseOK {
            return;
        }
        let Some(path) = chosen.URL().and_then(|url| url.path()) else {
            return;
        };
        let path = path.to_string();
        match std::fs::write(&path, &png) {
            Ok(()) => log::info!("image saved to {path}"),
            Err(e) => log::warn!("cannot save the image to {path}: {e}"),
        }
    });
    let ns_window = match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::AppKit(handle)) => {
            // SAFETY: winit's AppKit handle points to the window's live
            // content view, on the main thread.
            let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
            view.window()
        }
        _ => None,
    };
    match ns_window {
        Some(ns_window) => panel.beginSheetModalForWindow_completionHandler(&ns_window, &handler),
        None => handler.call((panel.runModal(),)),
    }
    None
}

/// Put text with its colours on the general pasteboard: as HTML, RTF and
/// plain text, so each application takes the richest it reads. Returns
/// whether it worked.
pub fn set_styled_clipboard(
    _clipboard: &mut arboard::Clipboard,
    text: &str,
    html: &str,
    rtf: &str,
) -> bool {
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeRTF, NSPasteboardTypeString,
    };
    use objc2_foundation::{NSData, NSString};

    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    // SAFETY: AppKit's pasteboard type constants, valid for the life of
    // the process.
    let (html_type, rtf_type, text_type) = unsafe {
        (
            NSPasteboardTypeHTML,
            NSPasteboardTypeRTF,
            NSPasteboardTypeString,
        )
    };
    let rtf = NSData::with_bytes(rtf.as_bytes());
    board.setString_forType(&NSString::from_str(html), html_type)
        & board.setData_forType(Some(&rtf), rtf_type)
        & board.setString_forType(&NSString::from_str(text), text_type)
}

/// What to tell the user when the clipboard cannot be opened (the log
/// has the error).
pub fn no_clipboard_notice() -> String {
    "Copy and paste stay within meltty: no system clipboard".to_owned()
}

/// Text of the primary selection: the clipboard on macOS.
pub fn primary_selection(clipboard: &mut arboard::Clipboard) -> Option<String> {
    clipboard.get_text().ok()
}

/// Whether the program that put what is on the general pasteboard marked
/// it as not to be kept ([`crate::clipboard::SECRET_PASTEBOARD_TYPES`]).
/// macOS has no primary selection: `primary` is the clipboard too.
pub fn clipboard_is_secret(_primary: bool) -> bool {
    pasteboard_is_secret(&objc2_app_kit::NSPasteboard::generalPasteboard())
}

/// Whether `board` holds something marked as not to be kept. Only its
/// types are read, never its contents.
fn pasteboard_is_secret(board: &objc2_app_kit::NSPasteboard) -> bool {
    let Some(types) = board.types() else {
        return false;
    };
    let types: Vec<String> = types.to_vec().iter().map(|t| t.to_string()).collect();
    crate::clipboard::offers_secret(types.iter().map(String::as_str))
}

#[cfg(test)]
mod tests {
    use objc2_foundation::NSRegistrationDomain;

    use super::*;

    #[test]
    fn press_and_hold_is_off_in_the_registration_domain() {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = NSString::from_str(PRESS_AND_HOLD);
        register_defaults();
        // SAFETY: a constant NSString of Foundation's.
        let registration = unsafe { NSRegistrationDomain };
        let registered = defaults
            .volatileDomainForName(registration)
            .objectForKey(&key)
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .map(|number| number.as_bool());
        assert_eq!(registered, Some(false));
    }
    #[test]
    fn pasteboards_marked_concealed_hold_secrets() {
        use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
        use objc2_foundation::NSString;

        // A pasteboard of the test's own: what the user copied is never
        // read or replaced.
        let board = NSPasteboard::pasteboardWithUniqueName();
        // SAFETY: an AppKit pasteboard type constant, valid for the life
        // of the process.
        let text_type = unsafe { NSPasteboardTypeString };
        let password = NSString::from_str("hunter2");
        board.clearContents();
        assert!(board.setString_forType(&password, text_type));
        assert!(!pasteboard_is_secret(&board), "plain text");
        for marker in crate::clipboard::SECRET_PASTEBOARD_TYPES {
            board.clearContents();
            board.setString_forType(&password, text_type);
            // As 1Password, Bitwarden and arboard's exclude_from_history
            // mark it.
            board.setString_forType(&NSString::from_str(""), &NSString::from_str(marker));
            assert!(pasteboard_is_secret(&board), "{marker}");
        }
        board.clearContents();
        assert!(!pasteboard_is_secret(&board), "empty");
        // SAFETY: -[NSPasteboard releaseGlobally] takes no arguments and
        // returns nothing; the pasteboard is not used after it.
        unsafe {
            let () = objc2::msg_send![&*board, releaseGlobally];
        }
    }

    #[test]
    fn title_double_clicks_follow_the_system_setting() {
        assert_eq!(double_click_action(None, false), TitleClick::Zoom);
        assert_eq!(
            double_click_action(Some("Maximize"), false),
            TitleClick::Zoom
        );
        assert_eq!(double_click_action(Some("Fill"), true), TitleClick::Zoom);
        assert_eq!(
            double_click_action(Some("Minimize"), false),
            TitleClick::Minimize
        );
        assert_eq!(double_click_action(Some("None"), true), TitleClick::Nothing);
        assert_eq!(double_click_action(None, true), TitleClick::Minimize);
    }

    #[test]
    fn a_link_to_a_bundled_binary_runs_it_by_its_own_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let macos = root.join("Applications/meltty.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let binary = macos.join("meltty");
        std::fs::write(&binary, "").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // `~/.local/bin/meltty`, absolute or relative, and through a
        // second link.
        let link = bin.join("meltty");
        std::os::unix::fs::symlink(&binary, &link).unwrap();
        assert_eq!(bundle_binary(&link), Some(binary.clone()));
        let relative = bin.join("relative");
        std::os::unix::fs::symlink(
            "../Applications/meltty.app/Contents/MacOS/meltty",
            &relative,
        )
        .unwrap();
        assert_eq!(bundle_binary(&relative), Some(binary.clone()));
        let chained = bin.join("chained");
        std::os::unix::fs::symlink(&link, &chained).unwrap();
        assert_eq!(bundle_binary(&chained), Some(binary.clone()));
        // Started in the bundle (by Launch Services, or through a linked
        // directory): macOS finds it.
        assert_eq!(bundle_binary(&binary), None);
        let apps = root.join("apps");
        std::os::unix::fs::symlink(root.join("Applications"), &apps).unwrap();
        assert_eq!(
            bundle_binary(&apps.join("meltty.app/Contents/MacOS/meltty")),
            None
        );
        // Builds outside a bundle and links to them stay as they are.
        let build = root.join("target/release");
        std::fs::create_dir_all(&build).unwrap();
        std::fs::write(build.join("meltty"), "").unwrap();
        std::os::unix::fs::symlink(build.join("meltty"), bin.join("dev")).unwrap();
        assert_eq!(bundle_binary(&build.join("meltty")), None);
        assert_eq!(bundle_binary(&bin.join("dev")), None);
        assert_eq!(bundle_binary(&bin.join("missing")), None);
    }
}
