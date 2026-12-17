//! What a clipboard's owner says about its text on Linux: whether it is
//! a password, by the `x-kde-passwordManagerHint` MIME type password
//! managers (KeePassXC, Bitwarden …) offer next to it, as KDE's Klipper
//! and other clipboard histories read it ([`SECRET_MIME_TYPE`]).
//!
//! arboard reads text but not the types offered with it, so the types
//! are asked for on a connection of their own: the Wayland compositor's
//! data-control protocol (as arboard uses it), else X11's `TARGETS` of
//! the selection (as arboard falls back to it, also under XWayland).

use std::time::{Duration, Instant};

use crate::clipboard::{SECRET_MIME_TYPE, offers_secret};

/// How long the owner of an X11 selection has to say what it offers.
const X11_TIMEOUT: Duration = Duration::from_millis(300);

/// Whether the clipboard (or the primary selection, `primary`) holds a
/// text its owner marked as a password. When that cannot be found out
/// (no clipboard service, an owner that does not answer), it may be one.
pub fn clipboard_is_secret(primary: bool) -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        match wayland_types(primary) {
            Ok(types) => return types.is_some_and(|t| offers_secret(t.iter().map(String::as_str))),
            Err(e) => log::debug!("clipboard types over Wayland: {e}"),
        }
    }
    match x11_offers_hint(primary) {
        Ok(secret) => secret,
        Err(e) => {
            log::debug!("clipboard types over X11: {e}");
            true
        }
    }
}

/// The MIME types the clipboard's owner offers over the Wayland
/// data-control protocol; `None` when nothing is there.
fn wayland_types(primary: bool) -> Result<Option<Vec<String>>, wl_clipboard_rs::paste::Error> {
    use wl_clipboard_rs::paste::{ClipboardType, Error, Seat, get_mime_types_ordered};

    let clipboard = if primary {
        ClipboardType::Primary
    } else {
        ClipboardType::Regular
    };
    match get_mime_types_ordered(clipboard, Seat::Unspecified) {
        Ok(types) => Ok(Some(types)),
        Err(Error::ClipboardEmpty | Error::NoSeats) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Why the X11 selection's types are unknown.
#[derive(Debug)]
enum X11Error {
    /// No X server, or it went away.
    Connection(String),
    /// The owner did not answer in time.
    Timeout,
}

impl std::fmt::Display for X11Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            X11Error::Connection(e) => f.write_str(e),
            X11Error::Timeout => write!(f, "no answer in {X11_TIMEOUT:?}"),
        }
    }
}

fn x11_error(e: impl std::fmt::Display) -> X11Error {
    X11Error::Connection(e.to_string())
}

/// Whether the owner of the X11 `CLIPBOARD` (or `PRIMARY`) selection
/// offers [`SECRET_MIME_TYPE`] among its `TARGETS`: asked on a window
/// of a connection of its own, which goes away after.
fn x11_offers_hint(primary: bool) -> Result<bool, X11Error> {
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, WindowClass};

    let (conn, screen) = x11rb::connect(None).map_err(x11_error)?;
    let atom = |name: &str, only_if_exists: bool| {
        conn.intern_atom(only_if_exists, name.as_bytes())
            .map_err(x11_error)?
            .reply()
            .map(|reply| reply.atom)
            .map_err(x11_error)
    };
    // No client ever named the hint: nobody offers it.
    let hint = atom(SECRET_MIME_TYPE, true)?;
    if hint == x11rb::NONE {
        return Ok(false);
    }
    let selection = atom(if primary { "PRIMARY" } else { "CLIPBOARD" }, false)?;
    let targets = atom("TARGETS", false)?;
    let property = atom("MELTTY_TARGETS", false)?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .map(|s| s.root)
        .ok_or_else(|| X11Error::Connection(format!("no screen {screen}")))?;
    let window = conn.generate_id().map_err(x11_error)?;
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    )
    .map_err(x11_error)?;
    conn.convert_selection(window, selection, targets, property, x11rb::CURRENT_TIME)
        .map_err(x11_error)?;
    conn.flush().map_err(x11_error)?;
    let deadline = Instant::now() + X11_TIMEOUT;
    let answered = loop {
        match conn.poll_for_event().map_err(x11_error)? {
            Some(Event::SelectionNotify(e)) if e.requestor == window => {
                break e.property != x11rb::NONE;
            }
            Some(_) => {}
            None if Instant::now() >= deadline => return Err(X11Error::Timeout),
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    };
    // No owner, or one that would not say: nothing marked.
    if !answered {
        return Ok(false);
    }
    // Atoms, whatever type the owner gave them (ICCCM says ATOM).
    let reply = conn
        .get_property(true, window, property, AtomEnum::ANY, 0, 1024)
        .map_err(x11_error)?
        .reply()
        .map_err(x11_error)?;
    let offered = reply
        .value32()
        .is_some_and(|mut atoms| atoms.any(|a| a == hint));
    // The connection's end destroys the window too.
    let _ = conn.destroy_window(window);
    Ok(offered)
}
