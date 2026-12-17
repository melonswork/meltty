//! Linux (X11 and Wayland): application id, the primary selection,
//! `xdg-open`, the unified title row as client-side decorations.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use arboard::{GetExtLinux, LinuxClipboardKind, SetExtLinux};
use meltty_config::Config;
use meltty_config::schema::Decorations;
use winit::event::Modifiers;
use winit::event_loop::{ActiveEventLoop, EventLoopBuilder};
use winit::keyboard::ModifiersState;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::platform::x11::WindowAttributesExtX11;
use winit::window::{Window, WindowAttributes};

use crate::input::keyboard::{self, RawKey};
use crate::layout::TitleBar;
use crate::platform::ButtonsExtent;

/// The application id (Wayland) and WM_CLASS (X11).
const APP_ID: &str = "meltty";

/// Set in the environment of a meltty started again under XWayland by
/// [`restart_if_no_gpu`]: its event loop uses X11.
pub const XWAYLAND_ENV: &str = "MELTTY_XWAYLAND";

/// Event loop settings: X11 when started again under XWayland.
pub fn event_loop<T>(builder: &mut EventLoopBuilder<T>, _background: bool) {
    if std::env::var_os(XWAYLAND_ENV).is_some() {
        log::warn!("running under XWayland: no graphics API could draw on Wayland");
        winit::platform::x11::EventLoopBuilderExtX11::with_x11(builder);
    }
}

/// When `error` is that no graphics API can draw to a window and meltty
/// runs on Wayland, start it again under X11 through XWayland, where
/// OpenGL can: without a Vulkan driver nothing draws on Wayland, as
/// wgpu's OpenGL asks EGL for configs with pbuffers, which Mesa's Wayland
/// platform has none of. Returns when meltty does not start again (not
/// that error, not on Wayland, no XWayland, started again already, or the
/// start failed); no window, so no program, was open yet.
pub fn restart_if_no_gpu(error: &anyhow::Error) {
    use std::os::unix::process::CommandExt;
    let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
    let restarted = std::env::var_os(XWAYLAND_ENV).is_some();
    let display = var("DISPLAY");
    let (no_gpu, wayland) = (no_gpu(error), var("WAYLAND_DISPLAY").is_some());
    if no_gpu && wayland && display.is_none() {
        log::warn!(
            "OpenGL cannot draw on Wayland and there is no XWayland (DISPLAY) to fall back \
             to: install a Vulkan driver (mesa-vulkan-drivers, vulkan-radeon, vulkan-intel, \
             nvidia-utils)"
        );
    }
    if !restart_under_xwayland(no_gpu, wayland, display.is_some(), restarted) {
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            log::warn!("cannot start meltty again under XWayland: {e}");
            return;
        }
    };
    log::warn!(
        "no graphics API can draw on this Wayland display (no Vulkan driver, and OpenGL \
         finds no EGL config there): starting again under XWayland (DISPLAY={})",
        display.unwrap_or_default()
    );
    let mut args = std::env::args_os();
    let mut command = Command::new(exe);
    if let Some(arg0) = args.next() {
        command.arg0(arg0);
    }
    let e = command.args(args).env(XWAYLAND_ENV, "1").exec();
    log::warn!("cannot start meltty again under XWayland: {e}");
}

/// Whether `error` says that no graphics API can draw to a window.
fn no_gpu(error: &anyhow::Error) -> bool {
    use meltty_render::RenderError;
    error.chain().any(|e| {
        matches!(
            e.downcast_ref::<RenderError>(),
            Some(RenderError::NoAdapter(_))
        )
    })
}

/// Whether meltty starts again under XWayland: no graphics API could
/// draw (`no_gpu`) on Wayland, XWayland is there (`x11`, `DISPLAY` is
/// set), and this is not that restart already.
fn restart_under_xwayland(no_gpu: bool, wayland: bool, x11: bool, restarted: bool) -> bool {
    no_gpu && wayland && x11 && !restarted
}

/// The error to report when the event loop cannot start, mostly for want
/// of a display (over ssh, in a console, with a stale `DISPLAY`): which
/// display meltty tried and winit's reason, without the source file and
/// line winit puts in front of it.
pub fn event_loop_error(error: winit::error::EventLoopError) -> anyhow::Error {
    let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
    let wayland = var("WAYLAND_DISPLAY").or_else(|| var("WAYLAND_SOCKET"));
    anyhow::anyhow!(display_error(
        &error.to_string(),
        wayland.as_deref(),
        var("DISPLAY").as_deref()
    ))
}

/// The message for [`event_loop_error`]: `message` is winit's, `wayland`
/// and `x11` the displays the environment names (winit tries Wayland
/// first).
fn display_error(message: &str, wayland: Option<&str>, x11: Option<&str>) -> String {
    let reason = message
        .strip_prefix("os error at ")
        .and_then(|rest| rest.split_once(": "))
        .map_or(message, |(_, reason)| reason)
        .trim_end_matches('.');
    match (wayland, x11) {
        (None, None) => "no display to open a window on: neither WAYLAND_DISPLAY nor DISPLAY \
             is set (start meltty in a Wayland or X11 session)"
            .to_owned(),
        (Some(display), _) => format!("cannot connect to the Wayland display {display}: {reason}"),
        (None, Some(display)) => format!("cannot connect to the X server {display}: {reason}"),
    }
}

/// Window attributes for the configuration.
pub fn window_attributes(attributes: WindowAttributes, _config: &Config) -> WindowAttributes {
    let attributes = WindowAttributesExtWayland::with_name(attributes, APP_ID, APP_ID);
    WindowAttributesExtX11::with_name(attributes, APP_ID, APP_ID)
}

/// Window attributes of the settings window: meltty's application id, so
/// the desktop groups it with the terminal windows.
pub fn settings_window_attributes(attributes: WindowAttributes) -> WindowAttributes {
    let attributes = WindowAttributesExtWayland::with_name(attributes, APP_ID, APP_ID);
    WindowAttributesExtX11::with_name(attributes, APP_ID, APP_ID)
}

/// Give the first window the startup notification token meltty was
/// started with (`XDG_ACTIVATION_TOKEN` on Wayland, `DESKTOP_STARTUP_ID`
/// on X11), so it gets the focus and the launcher stops showing that it
/// is starting. A token is good once: later windows get none. (Programs
/// in panes never see it: their environment drops it.)
pub fn startup_token(
    attributes: WindowAttributes,
    event_loop: &ActiveEventLoop,
) -> WindowAttributes {
    use std::sync::atomic::{AtomicBool, Ordering};
    use winit::platform::startup_notify::{
        EventLoopExtStartupNotify, WindowAttributesExtStartupNotify,
    };
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if TAKEN.swap(true, Ordering::Relaxed) {
        return attributes;
    }
    match event_loop.read_token_from_env() {
        Some(token) => attributes.with_activation_token(token),
        None => attributes,
    }
}

/// Bring `window` to the front with the keyboard focus, out of the
/// taskbar when it is minimized (on X11). Wayland lets an
/// app activate a window only with a token from the input that asked for
/// it, which meltty does not have for notification clicks (notify-rust
/// does not pass the notification server's token on), so there the
/// compositor is asked for attention instead: it highlights the window or
/// says that it is ready, as it sees fit.
pub fn focus_window(window: &Window) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let wayland = window
        .window_handle()
        .is_ok_and(|handle| matches!(handle.as_raw(), RawWindowHandle::Wayland(_)));
    if !wayland {
        // winit's `focus_window` leaves a minimized window minimized;
        // un-minimizing asks the window manager to activate it.
        if window.is_minimized() == Some(true) {
            window.set_minimized(false);
        }
        window.focus_window();
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        log::info!("Wayland does not let meltty raise its window; asking for attention instead");
    });
    window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
}

/// Undecorated windows get no resize edges from the window manager (the
/// frame that has them is gone), so meltty starts resizes from its own.
pub const UNDECORATED_EDGE_RESIZE: bool = true;

/// Lowest a unified title row gets, in logical pixels: about as high as
/// window managers draw their title bars.
const ROW_HEIGHT: f32 = 32.0;

/// The title bar of windows opened with `config`: the window manager's,
/// or a unified row meltty draws in place of its decorations.
/// Transparent title bars are macOS's: here they are plain ones.
pub fn title_bar(config: &Config) -> TitleBar {
    match config.window.decorations {
        Decorations::Unified => TitleBar::Unified(ROW_HEIGHT),
        Decorations::Full | Decorations::Transparent | Decorations::None => TitleBar::Native,
    }
}

/// Whether the window manager decorates windows for `decorations`: not
/// for `none`, nor for `unified`, whose row meltty draws itself.
pub fn system_decorations(decorations: Decorations) -> bool {
    !matches!(decorations, Decorations::None | Decorations::Unified)
}

/// The title bar a window with `current` has after the configuration
/// asked for `target` (`redecorated`: winit has just switched the window
/// manager's decorations on or off). The row needs nothing but the
/// decorations off, so every switch applies at once.
pub fn switched_title_bar(_current: TitleBar, target: TitleBar, _redecorated: bool) -> TitleBar {
    target
}

/// meltty draws the minimise, maximise and close buttons of a unified
/// row.
pub const DRAWS_WINDOW_BUTTONS: bool = true;

/// Only the right button (and the Menu key) opens the context menu.
pub const CONTROL_CLICK_OPENS_MENU: bool = false;

/// There is no menu bar to keep up to date (the menu button's menus are
/// built as they open).
pub const MENU_BAR: bool = false;

/// The longest time between the clicks of a double click (meltty's, as
/// for selecting words).
pub fn double_click_interval() -> Duration {
    crate::input::selection::MULTI_CLICK
}

/// Double-clicking the title row maximises the window, or restores it.
pub fn title_double_click(window: &Window) {
    window.set_maximized(!window.is_maximized());
}

/// The window buttons of the system: on Linux, meltty draws them in the
/// row instead.
#[derive(Debug)]
pub struct TitleButtons;

impl TitleButtons {
    /// Nothing to keep in place: meltty draws the buttons.
    pub fn new(_window: &Window) -> TitleButtons {
        TitleButtons
    }

    /// No system buttons take room in the row.
    pub fn place(&mut self, _needed: f32, _fullscreen: bool) -> Option<ButtonsExtent> {
        None
    }
}

/// Apply settings that can change while the window is open.
pub fn configure_window(_window: &Window, _config: &Config) {}

/// Alt is always Alt on Linux.
pub fn alt_is_alt(_config: &Config, _modifiers: &Modifiers) -> bool {
    true
}

/// Lock states of a key event, as far as the event shows them (winit
/// reports none): a keypad key that types a character means Num Lock is
/// on, a letter in the case Shift does not give that Caps Lock is.
pub fn lock_modifiers(raw: &RawKey<'_>, modifiers: ModifiersState) -> meltty_input::Modifiers {
    let mut locks = meltty_input::Modifiers::empty();
    locks.set(
        meltty_input::Modifiers::NUM_LOCK,
        keyboard::num_lock_shown(raw),
    );
    locks.set(
        meltty_input::Modifiers::CAPS_LOCK,
        keyboard::caps_lock_shown(raw, modifiers),
    );
    locks
}

/// Whether a process name is a helper that starts login shells, not a
/// program to name. Shells start directly on Linux.
pub fn is_session_helper(_name: &str) -> bool {
    false
}

/// The directory for files meltty can recreate: `$XDG_CACHE_HOME/meltty`,
/// else `~/.cache/meltty`.
pub fn cache_dir() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute());
    let base = match xdg {
        Some(dir) => dir,
        None => meltty_config::path::home_dir()?.join(".cache"),
    };
    Some(base.join("meltty"))
}

/// The directory for state kept between runs (the session):
/// `$XDG_STATE_HOME/meltty`, else `~/.local/state/meltty`.
pub fn state_dir() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute());
    let base = match xdg {
        Some(dir) => dir,
        None => meltty_config::path::home_dir()?.join(".local/state"),
    };
    Some(base.join("meltty"))
}

/// Started through a link, meltty runs as it is: Linux has no app
/// bundles to find.
pub fn run_from_bundle() {}

/// Shells too old for meltty's bash integration: none known by path.
pub const OLD_BASH: &[&str] = &[];

/// The menu bar: Linux has none (the title row's menu button opens the
/// same menus).
pub fn install_menu_bar(_keybindings: &meltty_config::Keybindings) {}

/// The menu bar's keys: there is no menu bar.
pub fn set_menu_keys(_keybindings: &meltty_config::Keybindings) {}

/// What the menu bar shows: there is no menu bar (`state` is not asked
/// for).
pub fn update_menu_bar(_state: impl FnOnce() -> crate::menu::bar::BarState) {}

/// Choose a menu bar item: there is no menu bar.
pub fn choose_menu_bar_item(_path: &[&str]) -> Option<bool> {
    None
}

/// Linux has no native menus: meltty draws them.
pub fn native_menus() -> bool {
    false
}

/// What is chosen in native menus: there are none on Linux.
pub fn on_menu_choice(_on_choose: Box<dyn Fn(crate::menu::MenuChoice) + Send + Sync>) {}

/// Native menus do not exist on Linux ([`native_menus`]).
pub fn popup_menu(
    _window: &Window,
    _menu: &crate::menu::Menu,
    _at: (f32, f32),
    _pane: crate::pane::PaneId,
) {
}

/// Play the desktop's bell sound with `canberra-gtk-play` if it is
/// installed (most GTK desktops); otherwise there is no sound.
pub fn beep() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static MISSING: AtomicBool = AtomicBool::new(false);
    if MISSING.load(Ordering::Relaxed) {
        return;
    }
    let child = Command::new("canberra-gtk-play")
        .args(["--id=bell", "--description=meltty bell"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match child {
        // Reaped on a thread so it does not linger as a zombie.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => {
            MISSING.store(true, Ordering::Relaxed);
            log::info!("no audible bell: canberra-gtk-play: {e}");
        }
    }
}

/// Open `path` with the desktop's handler.
pub fn open_in_editor(path: &Path) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("xdg-open").arg(path))
}

/// Open a web or mail `url` with the desktop's handler.
pub fn open_url(url: &str) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("xdg-open").arg(url))
}

/// Open `path` with the desktop's handler.
pub fn open_path(path: &Path) -> std::io::Result<()> {
    super::spawn_reaped(Command::new("xdg-open").arg(path))
}

/// Show `path` in the file manager: its directory opened (`xdg-open` has
/// no way to select a file).
pub fn reveal_path(path: &Path) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(path);
    super::spawn_reaped(Command::new("xdg-open").arg(dir))
}

/// Put `text` in the primary selection.
pub fn set_primary_selection(clipboard: &mut arboard::Clipboard, text: &str) {
    if let Err(e) = clipboard
        .set()
        .clipboard(LinuxClipboardKind::Primary)
        .text(text.to_owned())
    {
        log::debug!("cannot set the primary selection: {e}");
    }
}

/// Put an image (`size`, straight RGBA) on the clipboard. Returns
/// whether it worked.
pub fn set_clipboard_image(
    clipboard: &mut arboard::Clipboard,
    size: (u32, u32),
    rgba: &[u8],
    _png: &[u8],
) -> bool {
    let image = arboard::ImageData {
        width: size.0 as usize,
        height: size.1 as usize,
        bytes: std::borrow::Cow::Borrowed(rgba),
    };
    match clipboard.set_image(image) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("cannot copy the image: {e}");
            false
        }
    }
}

/// Save Image As…: without a toolkit there is no save dialog, so the
/// image goes to the pictures directory (see
/// [`crate::image_out::save_dir`]) as `name`, or `name 2` … Returns the
/// notice saying where.
pub fn save_image_as(_window: &Window, name: &str, png: Vec<u8>) -> Option<String> {
    let home = meltty_config::path::home_dir()?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let env = std::env::var("XDG_PICTURES_DIR").ok();
    let dir = crate::image_out::save_dir(&home, Some(&config), env.as_deref());
    let path = crate::image_out::free_path(&dir, name);
    Some(match std::fs::write(&path, png) {
        Ok(()) => format!("Image saved to {}", path.display()),
        Err(e) => format!("Cannot save the image to {}: {e}", path.display()),
    })
}

/// Put text with its colours on the clipboard: `html` as `text/html`,
/// `text` as plain text (`rtf` is for macOS). Returns whether it worked.
pub fn set_styled_clipboard(
    clipboard: &mut arboard::Clipboard,
    text: &str,
    html: &str,
    _rtf: &str,
) -> bool {
    match clipboard.set_html(html, Some(text)) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("cannot copy with colours: {e}");
            false
        }
    }
}

/// Text of the primary selection.
pub fn primary_selection(clipboard: &mut arboard::Clipboard) -> Option<String> {
    clipboard
        .get()
        .clipboard(LinuxClipboardKind::Primary)
        .text()
        .ok()
}

/// What to tell the user when the clipboard cannot be opened (the log
/// has the error): on Wayland that is a compositor without the
/// data-control protocol and without XWayland, which arboard falls back
/// to. Short enough for one line of a narrow window.
pub fn no_clipboard_notice() -> String {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    clipboard_notice(wayland).to_owned()
}

fn clipboard_notice(wayland: bool) -> &'static str {
    if wayland {
        "Copy and paste stay within meltty: no data-control protocol, no XWayland"
    } else {
        "Copy and paste stay within meltty: no system clipboard"
    }
}

/// The macOS Dock tile's progress bar: Linux has no portable equivalent.
#[derive(Debug, Default)]
pub struct Dock;

impl Dock {
    /// No tile.
    pub fn new() -> Dock {
        Dock
    }

    /// Nothing to show.
    pub fn show(&mut self, _bar: Option<crate::tabs::progress::BarShape>) {}
}

/// The system has no secure keyboard entry.
pub const HAS_SECURE_INPUT: bool = false;

/// No secure keyboard entry on Linux (X11 and Wayland compositors decide
/// who sees keystrokes).
pub fn set_secure_input(_on: bool) {}

/// Global hotkeys can be registered: on X11, not on Wayland (the
/// compositor owns the keyboard).
pub fn global_hotkeys(event_loop: &winit::event_loop::ActiveEventLoop) -> bool {
    use winit::platform::wayland::ActiveEventLoopExtWayland;
    !event_loop.is_wayland()
}

/// How long after losing the keyboard focus meltty still counts as in
/// front for a hotkey press. On X11 the hotkey is a key grab on the root
/// window: while its keys are down the grab takes the focus from meltty's
/// window (FocusOut with mode NotifyGrab, a focus loss to winit), and the
/// press reaches the app 10-50 ms later (the `global-hotkey` thread
/// polls). Nobody switches to another app and presses the hotkey within
/// this time. Wayland has no hotkey.
pub const HOTKEY_FOCUS_GRACE: Duration = Duration::from_millis(300);

/// Files dropped on a window arrive: on X11, not on Wayland (winit 0.30
/// has no Wayland drag and drop).
pub fn file_drops(event_loop: &winit::event_loop::ActiveEventLoop) -> bool {
    use winit::platform::wayland::ActiveEventLoopExtWayland;
    !event_loop.is_wayland()
}

/// There is no app-wide hide: the caller hides the windows.
pub fn hide_application() -> bool {
    false
}

/// Other applications are the desktop's business.
pub fn hide_other_applications() {}

/// Nothing app-wide to unhide.
pub fn show_application() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_display_is_named_without_winits_source_location() {
        let winit = "os error at /usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/\
                     winit-0.30.13/src/platform_impl/linux/mod.rs:765: neither WAYLAND_DISPLAY \
                     nor WAYLAND_SOCKET nor DISPLAY is set.";
        let message = display_error(winit, None, None);
        assert!(
            message.starts_with("no display to open a window on"),
            "{message}"
        );
        assert!(!message.contains("cargo"), "{message}");
        let winit = "os error at /usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/\
                     winit-0.30.13/src/platform_impl/linux/mod.rs:788: Failed to open \
                     connection to X server";
        assert_eq!(
            display_error(winit, None, Some(":42")),
            "cannot connect to the X server :42: Failed to open connection to X server"
        );
        assert_eq!(
            display_error(
                "os error at a.rs:1: no compositor.",
                Some("wayland-9"),
                Some(":0")
            ),
            "cannot connect to the Wayland display wayland-9: no compositor"
        );
        assert_eq!(
            display_error("not supported", None, Some(":0")),
            "cannot connect to the X server :0: not supported"
        );
    }

    #[test]
    fn the_clipboard_notice_names_what_wayland_lacks() {
        let wayland = clipboard_notice(true);
        assert!(wayland.contains("data-control"), "{wayland}");
        assert!(wayland.len() <= 80, "fits a narrow window: {wayland}");
        assert!(clipboard_notice(false).contains("no system clipboard"));
    }

    #[test]
    fn only_a_wayland_meltty_without_a_gpu_api_starts_again_under_xwayland() {
        assert!(restart_under_xwayland(true, true, true, false));
        assert!(!restart_under_xwayland(false, true, true, false), "drew");
        assert!(!restart_under_xwayland(true, false, true, false), "X11");
        assert!(
            !restart_under_xwayland(true, true, false, false),
            "no XWayland"
        );
        assert!(!restart_under_xwayland(true, true, true, true), "restarted");
    }

    #[test]
    fn a_window_without_a_gpu_api_is_told_from_other_failures() {
        use meltty_render::RenderError;
        let window = anyhow::Error::new(RenderError::NoAdapter("Backends(GL): no config".into()))
            .context("opening the window");
        assert!(no_gpu(&window));
        assert!(!no_gpu(&anyhow::Error::new(RenderError::DeviceLost)));
        assert!(!no_gpu(&anyhow::anyhow!("loading fonts")));
    }
}
