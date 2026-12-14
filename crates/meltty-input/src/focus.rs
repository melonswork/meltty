//! Focus in/out reports (xterm focus event mode, 1004).
//!
//! While the application has mode 1004 set, the terminal sends
//! [`FOCUS_IN`] (`CSI I`) when the pane gains keyboard focus and
//! [`FOCUS_OUT`] (`CSI O`) when it loses it. A pane has focus when its
//! window has focus and it is the window's focused pane, so the binary
//! reports for a pane both when the window's focus changes and when focus
//! moves between panes. The keyboard modes do not change these reports.

/// Sent when the pane gains focus.
pub const FOCUS_IN: &[u8] = b"\x1b[I";

/// Sent when the pane loses focus.
pub const FOCUS_OUT: &[u8] = b"\x1b[O";

/// Append the report for gaining (`focused`) or losing focus to `out`, if
/// `reporting` (mode 1004) is on. Returns whether anything was appended.
pub fn encode_focus(focused: bool, reporting: bool, out: &mut Vec<u8>) -> bool {
    if !reporting {
        return false;
    }
    out.extend_from_slice(if focused { FOCUS_IN } else { FOCUS_OUT });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_focus_changes() {
        let cases: [(bool, bool, &[u8]); 4] = [
            (true, true, b"\x1b[I"),
            (false, true, b"\x1b[O"),
            (true, false, b""),
            (false, false, b""),
        ];
        for (focused, reporting, want) in cases {
            let mut out = b"x".to_vec();
            let wrote = encode_focus(focused, reporting, &mut out);
            assert_eq!(wrote, !want.is_empty(), "{focused} {reporting}");
            assert_eq!(&out[1..], want, "{focused} {reporting}");
        }
    }
}
