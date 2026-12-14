//! Keybinding actions: one dispatch function for every
//! [`Action`](meltty_config::Action).
//!
//! Actions that concern one window run here against it; those that
//! concern the application (windows, quitting, the config file) come back
//! as a [`Request`] for `app.rs`.

use meltty_config::Action;
use meltty_term::Scroll;

use crate::app::Shared;
use crate::clipboard::Selection;
use crate::window::TermWindow;

/// What an action asks of the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Close the window the action ran in, with all its panes.
    CloseWindow,
    /// Open a new window.
    NewWindow,
    /// Quit meltty.
    Quit,
    /// Open the config file in an editor (created if missing).
    OpenConfigFile,
    /// Read the config file again.
    ReloadConfig,
}

/// Perform `action` in `window`.
pub fn perform(action: &Action, window: &mut TermWindow, shared: &mut Shared) -> Option<Request> {
    match action {
        Action::SendText(text) => window.write_input(text.as_bytes()),
        Action::Paste => window.paste(shared, Selection::Clipboard),
        Action::PasteSelection => window.paste(shared, Selection::Primary),
        Action::Copy => {
            // TODO(term): copy the selection once the terminal has one.
            log::debug!("copy: nothing is selected");
        }
        Action::ScrollLineUp => window.scroll(Scroll::Delta(1)),
        Action::ScrollLineDown => window.scroll(Scroll::Delta(-1)),
        Action::ScrollPageUp => window.scroll(Scroll::PageUp),
        Action::ScrollPageDown => window.scroll(Scroll::PageDown),
        Action::ScrollToTop => window.scroll(Scroll::Top),
        Action::ScrollToBottom => window.scroll(Scroll::Bottom),
        Action::ClearScrollback => window.update_focused(shared, |term| term.clear_scrollback()),
        // DECSTR: modes, colours and charsets, but not the text.
        Action::ResetTerminal => window.update_focused(shared, |term| term.advance(b"\x1b[!p")),
        Action::ResetAndClear => {
            window.update_focused(shared, |term| {
                term.reset();
                term.clear_scrollback();
            });
            // Form feed: shells and full-screen programs redraw.
            window.write_input(b"\x0c");
        }
        Action::IncreaseFontSize => window.zoom(1.0, shared),
        Action::DecreaseFontSize => window.zoom(-1.0, shared),
        Action::ResetFontSize => {
            let size = shared.settings.config.font.size;
            window.set_font_size(size, shared);
        }
        Action::ToggleFullscreen => window.toggle_fullscreen(),
        Action::ClosePane => {
            if window.close_focused_pane(shared) {
                return Some(Request::CloseWindow);
            }
        }
        Action::CloseWindow => return Some(Request::CloseWindow),
        Action::NewWindow => return Some(Request::NewWindow),
        Action::Quit => return Some(Request::Quit),
        Action::OpenConfigFile => return Some(Request::OpenConfigFile),
        Action::ReloadConfig => return Some(Request::ReloadConfig),
        // TODO(app): stage 2: splits, tabs, pane focus and resizing, zoom,
        // broadcast input, search, selection, prompt jumps.
        other => log::info!("{other}: not available yet"),
    }
    None
}
