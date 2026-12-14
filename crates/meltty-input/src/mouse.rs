//! Mouse event → bytes for the PTY.
//!
//! [`encode_mouse`] reports a [`MouseEvent`] the way the application asked
//! for with the xterm mouse modes ([`MouseModes`]):
//!
//! - Which events are reported depends on the [`MouseProtocol`]
//!   ([`is_reported`]): X10 (9) reports presses of the left, middle and
//!   right buttons without modifiers; Normal (1000) presses and releases of
//!   all buttons (wheel "buttons" have presses only); ButtonEvent (1002) also
//!   motion while a button is held; AnyEvent (1003) all motion.
//! - The button code is the button (left 0, middle 1, right 2, wheel up 64,
//!   down 65, left 66, right 67, back 128, forward 129) plus Shift 4, Alt 8
//!   and Ctrl 16, plus 32 for motion; motion without a button uses 3 as the
//!   button, and so do releases except in the SGR encodings, which keep the
//!   button and end with `m` instead of `M`. Super cannot be encoded.
//! - The [`MouseEncoding`] decides the format: Default `CSI M Cb Cx Cy`
//!   (bytes `32 + value`; events at columns or rows past 223 are dropped, as
//!   they cannot be encoded), UTF-8 (1005, the same values as UTF-8
//!   characters, up to 2015), SGR (1006) `CSI < Cb ; Cx ; Cy M`, URXVT
//!   (1015) `CSI 32+Cb ; Cx ; Cy M` and SGR-pixels (1016), which is SGR with
//!   pixel coordinates. Coordinates are 1-based on the wire.
//!
//! The caller decides when an event is a mouse report at all (not a
//! selection, not a click on a link, not with the "bypass" modifier) and
//! sends motion only when the cell (or, for SGR-pixels, the pixel) changes.
//!
//! [`encode_alternate_scroll`] turns the wheel into cursor keys for
//! applications on the alternate screen that did not enable mouse reporting
//! (xterm's alternateScroll, mode 1007).

use crate::key::{Key, KeyEvent, Modifiers, NamedKey};
use crate::keyboard::encode_key;
use crate::modes::{KeyboardModes, MouseEncoding, MouseModes, MouseProtocol};
use crate::write::{csi, decimal, utf8};

/// A mouse button, including the wheel directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// The primary button.
    Left,
    /// The middle button (wheel click).
    Middle,
    /// The secondary button.
    Right,
    /// One step of the wheel away from the user.
    WheelUp,
    /// One step of the wheel towards the user.
    WheelDown,
    /// One step of horizontal scrolling to the left.
    WheelLeft,
    /// One step of horizontal scrolling to the right.
    WheelRight,
    /// The "back" side button.
    Back,
    /// The "forward" side button.
    Forward,
}

impl MouseButton {
    /// Whether this is a wheel direction rather than a real button.
    pub fn is_wheel(self) -> bool {
        matches!(
            self,
            MouseButton::WheelUp
                | MouseButton::WheelDown
                | MouseButton::WheelLeft
                | MouseButton::WheelRight
        )
    }

    /// The xterm button number, without modifiers.
    fn code(self) -> u32 {
        match self {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::WheelUp => 64,
            MouseButton::WheelDown => 65,
            MouseButton::WheelLeft => 66,
            MouseButton::WheelRight => 67,
            MouseButton::Back => 128,
            MouseButton::Forward => 129,
        }
    }
}

/// What happened to the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MouseAction {
    /// A button was pressed or the wheel turned one step.
    #[default]
    Press,
    /// A button was released.
    Release,
    /// The pointer moved.
    Motion,
}

/// A mouse event over the terminal grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseEvent {
    /// The button pressed or released. For motion, the button held (the
    /// lowest one if several are, like xterm), or `None`; wheel directions
    /// count as `None`. Presses and releases without a button are ignored.
    pub button: Option<MouseButton>,
    /// Press, release or motion.
    pub action: MouseAction,
    /// Modifiers held; Shift, Alt and Ctrl are reported.
    pub mods: Modifiers,
    /// 0-based column of the cell under the pointer.
    pub col: u32,
    /// 0-based row of the cell under the pointer.
    pub row: u32,
    /// 0-based horizontal pixel position in the grid, for SGR-pixels.
    pub x: u32,
    /// 0-based vertical pixel position in the grid, for SGR-pixels.
    pub y: u32,
}

/// Highest 1-based coordinate the Default encoding can carry.
const DEFAULT_LIMIT: u32 = 255 - 32;
/// Highest 1-based coordinate the UTF-8 encoding can carry.
const UTF8_LIMIT: u32 = 2047 - 32;

/// Whether `protocol` reports `event`.
pub fn is_reported(event: &MouseEvent, protocol: MouseProtocol) -> bool {
    let button = event.button;
    match (protocol, event.action) {
        (MouseProtocol::Off, _) => false,
        (MouseProtocol::X10, MouseAction::Press) => matches!(
            button,
            Some(MouseButton::Left | MouseButton::Middle | MouseButton::Right)
        ),
        (MouseProtocol::X10, _) => false,
        (_, MouseAction::Press) => button.is_some(),
        // The wheel has no releases.
        (_, MouseAction::Release) => button.is_some_and(|b| !b.is_wheel()),
        (MouseProtocol::Normal, MouseAction::Motion) => false,
        (MouseProtocol::ButtonEvent, MouseAction::Motion) => held(event).is_some(),
        (MouseProtocol::AnyEvent, MouseAction::Motion) => true,
    }
}

/// The button held during motion; wheel directions are not held.
fn held(event: &MouseEvent) -> Option<MouseButton> {
    event.button.filter(|b| !b.is_wheel())
}

/// Append the report for `event` to `out`, if `modes` report it.
///
/// Returns whether anything was appended: `false` when the protocol does not
/// report the event, or the position cannot be encoded.
pub fn encode_mouse(event: &MouseEvent, modes: &MouseModes, out: &mut Vec<u8>) -> bool {
    if !is_reported(event, modes.protocol) {
        return false;
    }
    let sgr = matches!(
        modes.encoding,
        MouseEncoding::Sgr | MouseEncoding::SgrPixels
    );
    let mut code = match event.action {
        MouseAction::Press => event.button.map_or(3, MouseButton::code),
        MouseAction::Release if sgr => event.button.map_or(3, MouseButton::code),
        MouseAction::Release => 3,
        MouseAction::Motion => 32 + held(event).map_or(3, MouseButton::code),
    };
    if modes.protocol != MouseProtocol::X10 {
        let mods = event.mods;
        code += 4 * u32::from(mods.contains(Modifiers::SHIFT))
            + 8 * u32::from(mods.contains(Modifiers::ALT))
            + 16 * u32::from(mods.contains(Modifiers::CTRL));
    }
    let (x, y) = if modes.encoding == MouseEncoding::SgrPixels {
        (event.x.saturating_add(1), event.y.saturating_add(1))
    } else {
        (event.col.saturating_add(1), event.row.saturating_add(1))
    };
    match modes.encoding {
        MouseEncoding::Default => {
            if x > DEFAULT_LIMIT || y > DEFAULT_LIMIT {
                return false;
            }
            out.extend_from_slice(b"\x1b[M");
            for value in [code, x, y] {
                // All values are at most 223 here, so 32 + value fits a byte.
                out.push(u8::try_from(32 + value).unwrap_or(u8::MAX));
            }
        }
        MouseEncoding::Utf8 => {
            if x > UTF8_LIMIT || y > UTF8_LIMIT {
                return false;
            }
            out.extend_from_slice(b"\x1b[M");
            for value in [code, x, y] {
                // At most 2047: always a valid scalar value.
                utf8(out, char::from_u32(32 + value).unwrap_or(' '));
            }
        }
        MouseEncoding::Sgr | MouseEncoding::SgrPixels => {
            out.extend_from_slice(b"\x1b[<");
            numbers(out, code, x, y);
            out.push(if event.action == MouseAction::Release {
                b'm'
            } else {
                b'M'
            });
        }
        MouseEncoding::Urxvt => {
            csi(out);
            numbers(out, 32 + code, x, y);
            out.push(b'M');
        }
    }
    true
}

fn numbers(out: &mut Vec<u8>, code: u32, x: u32, y: u32) {
    decimal(out, code);
    out.push(b';');
    decimal(out, x);
    out.push(b';');
    decimal(out, y);
}

/// Whether wheel events should be sent as cursor keys: the application is on
/// the alternate screen, has not enabled mouse reporting, and alternate
/// scroll mode (1007) is on.
pub fn uses_alternate_scroll(modes: &MouseModes, alt_screen: bool) -> bool {
    alt_screen && modes.alternate_scroll && modes.protocol == MouseProtocol::Off
}

/// Most cursor key presses one wheel event turns into.
pub const MAX_ALTERNATE_SCROLL_LINES: u32 = 256;

/// Append `lines` Up (wheel up) or Down (wheel down) cursor key presses for
/// alternate scroll, encoded like real key presses (so DECCKM and the kitty
/// flags apply). `lines` is capped at [`MAX_ALTERNATE_SCROLL_LINES`].
/// Horizontal wheel and other buttons append nothing. Returns whether
/// anything was appended.
pub fn encode_alternate_scroll(
    button: MouseButton,
    lines: u32,
    modes: &KeyboardModes,
    out: &mut Vec<u8>,
) -> bool {
    let key = match button {
        MouseButton::WheelUp => NamedKey::ArrowUp,
        MouseButton::WheelDown => NamedKey::ArrowDown,
        _ => return false,
    };
    let event = KeyEvent {
        key: Key::Named(key),
        ..KeyEvent::default()
    };
    let mut wrote = false;
    for _ in 0..lines.min(MAX_ALTERNATE_SCROLL_LINES) {
        wrote |= encode_key(&event, modes, out);
    }
    wrote
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::KittyKeyboardFlags;

    const S: Modifiers = Modifiers::SHIFT;
    const A: Modifiers = Modifiers::ALT;
    const C: Modifiers = Modifiers::CTRL;

    fn ev(button: Option<MouseButton>, action: MouseAction, col: u32, row: u32) -> MouseEvent {
        MouseEvent {
            button,
            action,
            col,
            row,
            ..MouseEvent::default()
        }
    }

    fn press(b: MouseButton, col: u32, row: u32) -> MouseEvent {
        ev(Some(b), MouseAction::Press, col, row)
    }

    fn release(b: MouseButton, col: u32, row: u32) -> MouseEvent {
        ev(Some(b), MouseAction::Release, col, row)
    }

    fn motion(b: Option<MouseButton>, col: u32, row: u32) -> MouseEvent {
        ev(b, MouseAction::Motion, col, row)
    }

    fn with(mut e: MouseEvent, mods: Modifiers) -> MouseEvent {
        e.mods = mods;
        e
    }

    fn modes(protocol: MouseProtocol, encoding: MouseEncoding) -> MouseModes {
        MouseModes {
            protocol,
            encoding,
            alternate_scroll: false,
        }
    }

    #[track_caller]
    fn check(modes: &MouseModes, cases: &[(MouseEvent, &[u8])]) {
        let mut failures = Vec::new();
        for (e, want) in cases {
            let mut out = Vec::new();
            let wrote = encode_mouse(e, modes, &mut out);
            assert_eq!(wrote, !out.is_empty());
            if out != *want {
                failures.push(format!(
                    "{e:?}: want {} got {}",
                    want.escape_ascii(),
                    out.escape_ascii()
                ));
            }
        }
        assert!(failures.is_empty(), "{modes:?}:\n{}", failures.join("\n"));
    }

    use MouseButton::*;

    #[test]
    fn off_reports_nothing() {
        for encoding in [MouseEncoding::Default, MouseEncoding::Sgr] {
            check(
                &modes(MouseProtocol::Off, encoding),
                &[
                    (press(Left, 0, 0), b""),
                    (release(Left, 0, 0), b""),
                    (press(WheelUp, 0, 0), b""),
                    (motion(None, 1, 1), b""),
                ],
            );
        }
    }

    #[test]
    fn x10_reports_presses_without_modifiers() {
        check(
            &modes(MouseProtocol::X10, MouseEncoding::Default),
            &[
                (press(Left, 0, 0), b"\x1b[M !!"),
                (press(Middle, 1, 2), b"\x1b[M!\"#"),
                (press(Right, 0, 0), b"\x1b[M\"!!"),
                (with(press(Left, 0, 0), S | A | C), b"\x1b[M !!"),
                (release(Left, 0, 0), b""),
                (press(WheelUp, 0, 0), b""),
                (press(Back, 0, 0), b""),
                (motion(Some(Left), 1, 1), b""),
                (motion(None, 1, 1), b""),
            ],
        );
        check(
            &modes(MouseProtocol::X10, MouseEncoding::Sgr),
            &[(press(Right, 4, 9), b"\x1b[<2;5;10M")],
        );
    }

    #[test]
    fn normal_reports_presses_and_releases() {
        check(
            &modes(MouseProtocol::Normal, MouseEncoding::Default),
            &[
                (press(Left, 0, 0), b"\x1b[M !!"),
                (release(Left, 0, 0), b"\x1b[M#!!"),
                (release(Right, 0, 0), b"\x1b[M#!!"),
                (with(release(Right, 0, 0), C), b"\x1b[M3!!"),
                (press(Middle, 9, 4), b"\x1b[M!*%"),
                (with(press(Right, 9, 4), C), b"\x1b[M2*%"),
                (with(press(Left, 0, 0), S), b"\x1b[M$!!"),
                (with(press(Left, 0, 0), A), b"\x1b[M(!!"),
                (with(press(Left, 0, 0), S | A | C), b"\x1b[M<!!"),
                // Super cannot be encoded and is left out.
                (with(press(Left, 0, 0), Modifiers::SUPER), b"\x1b[M !!"),
                (press(WheelUp, 0, 0), b"\x1b[M`!!"),
                (press(WheelDown, 0, 0), b"\x1b[Ma!!"),
                (press(WheelLeft, 0, 0), b"\x1b[Mb!!"),
                (press(WheelRight, 0, 0), b"\x1b[Mc!!"),
                (with(press(WheelUp, 0, 0), C), b"\x1b[Mp!!"),
                (release(WheelUp, 0, 0), b""),
                (press(Back, 0, 0), b"\x1b[M\xa0!!"),
                (press(Forward, 0, 0), b"\x1b[M\xa1!!"),
                (release(Back, 0, 0), b"\x1b[M#!!"),
                (motion(Some(Left), 1, 1), b""),
                (motion(None, 1, 1), b""),
                (ev(None, MouseAction::Press, 0, 0), b""),
                (ev(None, MouseAction::Release, 0, 0), b""),
            ],
        );
    }

    #[test]
    fn button_event_reports_drags() {
        check(
            &modes(MouseProtocol::ButtonEvent, MouseEncoding::Default),
            &[
                (motion(Some(Left), 2, 3), b"\x1b[M@#$"),
                (motion(Some(Right), 2, 3), b"\x1b[MB#$"),
                (with(motion(Some(Left), 2, 3), S), b"\x1b[MD#$"),
                (motion(None, 2, 3), b""),
                (motion(Some(WheelUp), 2, 3), b""),
                (press(Left, 2, 3), b"\x1b[M #$"),
                (release(Left, 2, 3), b"\x1b[M##$"),
            ],
        );
    }

    #[test]
    fn any_event_reports_all_motion() {
        check(
            &modes(MouseProtocol::AnyEvent, MouseEncoding::Default),
            &[
                (motion(None, 2, 3), b"\x1b[MC#$"),
                (motion(Some(WheelDown), 2, 3), b"\x1b[MC#$"),
                (motion(Some(Middle), 2, 3), b"\x1b[MA#$"),
                (with(motion(None, 2, 3), A), b"\x1b[MK#$"),
            ],
        );
    }

    #[test]
    fn sgr_encoding() {
        let sgr = modes(MouseProtocol::AnyEvent, MouseEncoding::Sgr);
        check(
            &sgr,
            &[
                (press(Left, 0, 0), b"\x1b[<0;1;1M"),
                (release(Left, 0, 0), b"\x1b[<0;1;1m"),
                (release(Right, 4, 9), b"\x1b[<2;5;10m"),
                (with(release(Middle, 0, 0), C), b"\x1b[<17;1;1m"),
                (press(WheelUp, 9, 9), b"\x1b[<64;10;10M"),
                (with(press(WheelDown, 9, 9), S), b"\x1b[<69;10;10M"),
                (press(WheelRight, 0, 0), b"\x1b[<67;1;1M"),
                (press(Forward, 0, 0), b"\x1b[<129;1;1M"),
                (motion(Some(Left), 300, 400), b"\x1b[<32;301;401M"),
                (motion(None, 300, 400), b"\x1b[<35;301;401M"),
                (with(press(Left, 0, 0), S | A | C), b"\x1b[<28;1;1M"),
                // No coordinate limit.
                (press(Left, 9998, 4999), b"\x1b[<0;9999;5000M"),
                (press(Left, u32::MAX, 0), b"\x1b[<0;4294967295;1M"),
            ],
        );
    }

    #[test]
    fn sgr_pixel_encoding() {
        let e = MouseEvent {
            button: Some(Left),
            action: MouseAction::Press,
            col: 3,
            row: 1,
            x: 150,
            y: 20,
            mods: Modifiers::empty(),
        };
        let release = MouseEvent {
            action: MouseAction::Release,
            ..e
        };
        check(
            &modes(MouseProtocol::Normal, MouseEncoding::SgrPixels),
            &[(e, b"\x1b[<0;151;21M"), (release, b"\x1b[<0;151;21m")],
        );
    }

    #[test]
    fn urxvt_encoding() {
        check(
            &modes(MouseProtocol::AnyEvent, MouseEncoding::Urxvt),
            &[
                (press(Left, 0, 0), b"\x1b[32;1;1M"),
                (release(Left, 0, 0), b"\x1b[35;1;1M"),
                (press(WheelUp, 4, 9), b"\x1b[96;5;10M"),
                (motion(None, 300, 400), b"\x1b[67;301;401M"),
                (with(press(Right, 0, 0), C), b"\x1b[50;1;1M"),
            ],
        );
    }

    #[test]
    fn utf8_encoding() {
        check(
            &modes(MouseProtocol::Normal, MouseEncoding::Utf8),
            &[
                (press(Left, 0, 0), b"\x1b[M !!"),
                // 32 + 1 + 94 = 127 still fits one byte, 128 needs two.
                (press(Left, 94, 95), b"\x1b[M \x7f\xc2\x80"),
                (press(Left, 2014, 0), b"\x1b[M \xdf\xbf!"),
                (press(Left, 2015, 0), b""),
                (press(Left, 0, 2015), b""),
                (press(Back, 0, 0), b"\x1b[M\xc2\xa0!!"),
                (release(Left, 300, 300), b"\x1b[M#\xc5\x8d\xc5\x8d"),
            ],
        );
    }

    #[test]
    fn default_encoding_drops_unencodable_positions() {
        check(
            &modes(MouseProtocol::Normal, MouseEncoding::Default),
            &[
                (press(Left, 222, 222), b"\x1b[M \xff\xff"),
                (press(Left, 223, 0), b""),
                (press(Left, 0, 223), b""),
                (press(Left, u32::MAX, u32::MAX), b""),
            ],
        );
    }

    #[test]
    fn reported_events() {
        let all = [
            press(Left, 0, 0),
            release(Left, 0, 0),
            press(WheelUp, 0, 0),
            release(WheelUp, 0, 0),
            motion(Some(Left), 0, 0),
            motion(None, 0, 0),
        ];
        let table: [(MouseProtocol, [bool; 6]); 5] = [
            (MouseProtocol::Off, [false; 6]),
            (
                MouseProtocol::X10,
                [true, false, false, false, false, false],
            ),
            (
                MouseProtocol::Normal,
                [true, true, true, false, false, false],
            ),
            (
                MouseProtocol::ButtonEvent,
                [true, true, true, false, true, false],
            ),
            (
                MouseProtocol::AnyEvent,
                [true, true, true, false, true, true],
            ),
        ];
        for (protocol, want) in table {
            for (e, want) in all.iter().zip(want) {
                assert_eq!(is_reported(e, protocol), want, "{protocol:?} {e:?}");
            }
        }
    }

    #[test]
    fn alternate_scroll_mode() {
        let on = MouseModes {
            alternate_scroll: true,
            ..MouseModes::default()
        };
        assert!(uses_alternate_scroll(&on, true));
        assert!(!uses_alternate_scroll(&on, false));
        assert!(!uses_alternate_scroll(&MouseModes::default(), true));
        let reporting = MouseModes {
            protocol: MouseProtocol::Normal,
            ..on
        };
        assert!(!uses_alternate_scroll(&reporting, true));
    }

    #[test]
    fn alternate_scroll_sends_cursor_keys() {
        let enc = |button, lines, modes: &KeyboardModes| {
            let mut out = Vec::new();
            let wrote = encode_alternate_scroll(button, lines, modes, &mut out);
            assert_eq!(wrote, !out.is_empty());
            out
        };
        let normal = KeyboardModes::default();
        let app = KeyboardModes {
            app_cursor: true,
            ..KeyboardModes::default()
        };
        let kitty = KeyboardModes {
            kitty: KittyKeyboardFlags::DISAMBIGUATE_ESCAPE_CODES
                | KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES,
            app_cursor: true,
            ..KeyboardModes::default()
        };
        assert_eq!(enc(WheelUp, 3, &normal), b"\x1b[A\x1b[A\x1b[A");
        assert_eq!(enc(WheelDown, 1, &normal), b"\x1b[B");
        assert_eq!(enc(WheelUp, 2, &app), b"\x1bOA\x1bOA");
        assert_eq!(enc(WheelDown, 1, &kitty), b"\x1b[B");
        assert_eq!(enc(WheelUp, 0, &normal), b"");
        assert_eq!(enc(WheelLeft, 3, &normal), b"");
        assert_eq!(enc(Left, 3, &normal), b"");
        assert_eq!(enc(WheelUp, u32::MAX, &normal).len(), 3 * 256);
    }
}
