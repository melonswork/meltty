//! Legacy (xterm) key encoding, used when no kitty keyboard flags that
//! change the encoding are active. See the module docs of
//! [`crate::keyboard`] for the rules.

use super::{Func, Kind, Kp, printable_text, produced_char, us_shifted};
use crate::key::{KeyEvent, KeyState, Modifiers};
use crate::modes::KeyboardModes;
use crate::write::{ESC, csi, decimal, ss3, utf8};

/// Modifiers that have no legacy encoding for character keys.
const NO_LEGACY: Modifiers = Modifiers::SUPER
    .union(Modifiers::HYPER)
    .union(Modifiers::META);

pub(super) fn encode(ev: &KeyEvent, kind: Kind, modes: &KeyboardModes, out: &mut Vec<u8>) {
    if ev.state == KeyState::Release {
        return;
    }
    match kind {
        Kind::Text(c) => text_key(ev, c, modes, out),
        Kind::Func(f) => func_key(ev, f, modes, out),
    }
}

/// The xterm modifier parameter: 1 + the modifier bits (locks excluded).
pub(super) fn param(mods: Modifiers) -> u32 {
    1 + u32::from(mods.bindable().bits())
}

/// The X11 `XLookupString` Control mapping.
fn x11_ctrl(c: char) -> Option<u8> {
    match c {
        // `c` is ASCII in all arms, so the casts cannot truncate.
        '@'..='~' | ' ' => Some(c as u8 & 0x1f),
        '2' => Some(0x00),
        '3'..='7' => Some(c as u8 - b'3' + 0x1b),
        '8' => Some(0x7f),
        '/' => Some(0x1f),
        _ => None,
    }
}

/// The byte Ctrl+`c` sends: the X11 mapping, plus xterm's own `ctrl+?` → DEL.
pub(super) fn ctrl_map(c: char) -> Option<u8> {
    match c {
        '?' => Some(0x7f),
        c => x11_ctrl(c),
    }
}

/// `produced` if it is ASCII, else the US-layout key at the same position
/// (shifted like the event), else `produced`.
pub(super) fn ascii_char(ev: &KeyEvent, produced: char, shift: bool) -> char {
    if produced.is_ascii() {
        return produced;
    }
    match ev.base_layout {
        Some(base) if base.is_ascii() && shift => us_shifted(base),
        Some(base) if base.is_ascii() => base,
        _ => produced,
    }
}

fn text_key(ev: &KeyEvent, key: char, modes: &KeyboardModes, out: &mut Vec<u8>) {
    let all = ev.mods.bindable();
    let shift = all.contains(Modifiers::SHIFT);
    let produced = produced_char(ev, key, shift);
    // Use the US-layout key only for shortcuts, never for typed text.
    let c = if (all - Modifiers::SHIFT).is_empty() {
        produced
    } else {
        ascii_char(ev, produced, shift)
    };
    if modify_other_text(c, all, modes) {
        other_key(u32::from(c), all, out);
        return;
    }

    let mut mods = all;
    if !modes.alt_sends_escape {
        mods.remove(Modifiers::ALT);
    }
    let rest = mods - Modifiers::SHIFT;
    if rest.is_empty() {
        match printable_text(ev) {
            Some(text) => out.extend_from_slice(text.as_bytes()),
            None => utf8(out, produced),
        }
        return;
    }
    if rest.intersects(NO_LEGACY) {
        return;
    }
    if rest.contains(Modifiers::ALT) {
        out.push(ESC);
    }
    match ctrl_map(c) {
        Some(byte) if rest.contains(Modifiers::CTRL) => out.push(byte),
        _ => utf8(out, c),
    }
}

/// The effective modifyOtherKeys level: 0, 1 or 2 (3 and up act as 2).
fn mok_level(modes: &KeyboardModes) -> u8 {
    modes.modify_other_keys.min(2)
}

/// The modifiers modifyOtherKeys decides on. With `alt_sends_escape` Alt is
/// handled by the ESC prefix instead (xterm's `altSendsEscape`), so it is
/// excluded.
fn mok_mods(mods: Modifiers, modes: &KeyboardModes) -> Modifiers {
    if modes.alt_sends_escape {
        mods - Modifiers::ALT
    } else {
        mods
    }
}

/// Whether a character key is sent as `CSI 27 ; m ; code ~`. This mirrors
/// xterm's `ModifyOtherKeys` and `allowedCharModifiers`.
fn modify_other_text(c: char, all: Modifiers, modes: &KeyboardModes) -> bool {
    let level = mok_level(modes);
    let mut s = mok_mods(all, modes);
    if level == 0 || s.is_empty() {
        return false;
    }
    // Characters that combine with Ctrl into a control character.
    let control_input = matches!(c, '@'..='\x7f');
    if level >= 2 {
        return control_input
            || (s == Modifiers::SHIFT && c == ' ')
            || !(s - Modifiers::SHIFT).is_empty();
    }
    // Level 1 leaves the well-known combinations alone: Ctrl or Shift with
    // a letter, Ctrl with a key that has a control-character mapping, and
    // Shift with a printable key.
    let alias = s.contains(Modifiers::CTRL) && x11_ctrl(c).is_some();
    if control_input && (s - Modifiers::CTRL).is_empty() {
        // Keep Ctrl as is.
    } else if alias {
        if (s - (Modifiers::CTRL | Modifiers::SHIFT)).is_empty() {
            return false;
        }
    } else if !s.contains(Modifiers::CTRL) {
        s.remove(Modifiers::SHIFT);
    }
    if s.is_empty() {
        false
    } else if control_input {
        s != Modifiers::CTRL && s != Modifiers::SHIFT
    } else if alias {
        s != Modifiers::SHIFT && !(s - Modifiers::CTRL).is_empty()
    } else {
        true
    }
}

/// xterm's `CSI 27 ; m ; code ~` for modified "other" keys.
fn other_key(code: u32, mods: Modifiers, out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b[27;");
    decimal(out, param(mods));
    out.push(b';');
    decimal(out, code);
    out.push(b'~');
}

fn func_key(ev: &KeyEvent, f: Func, modes: &KeyboardModes, out: &mut Vec<u8>) {
    let mods = ev.mods.bindable();
    match f {
        Func::Enter => enter(mods, modes, out),
        Func::Tab => tab(mods, modes, out),
        Func::Backspace => backspace(mods, modes, out),
        Func::Escape => escape(mods, modes, out),
        Func::Up | Func::Kp(Kp::Up) => cursor(b'A', mods, modes, out),
        Func::Down | Func::Kp(Kp::Down) => cursor(b'B', mods, modes, out),
        Func::Right | Func::Kp(Kp::Right) => cursor(b'C', mods, modes, out),
        Func::Left | Func::Kp(Kp::Left) => cursor(b'D', mods, modes, out),
        Func::Begin => cursor(b'E', mods, modes, out),
        Func::End | Func::Kp(Kp::End) => cursor(b'F', mods, modes, out),
        Func::Home | Func::Kp(Kp::Home) => cursor(b'H', mods, modes, out),
        Func::Insert | Func::Kp(Kp::Insert) => tilde(2, mods, out),
        Func::Delete | Func::Kp(Kp::Delete) => tilde(3, mods, out),
        Func::PageUp | Func::Kp(Kp::PageUp) => tilde(5, mods, out),
        Func::PageDown | Func::Kp(Kp::PageDown) => tilde(6, mods, out),
        Func::Menu => tilde(29, mods, out),
        Func::F(n @ 1..=4) => pf_key(b'P' + (n - 1), mods, out),
        Func::F(n) => {
            if let Some(code) = xterm_fkey(n) {
                tilde(code, mods, out);
            }
        }
        Func::Kp(Kp::Enter) => {
            if app_keypad(ev, modes) {
                keypad_app(b'M', mods, out);
            } else {
                enter(mods, modes, out);
            }
        }
        Func::Kp(kp) => {
            let Some(c) = kp.char() else { return };
            if app_keypad(ev, modes) {
                keypad_app(keypad_final(kp), mods, out);
                return;
            }
            // xterm sends the keypad character regardless of Shift and Ctrl.
            if mods.intersects(NO_LEGACY) {
                return;
            }
            if mods.contains(Modifiers::ALT) && modes.alt_sends_escape {
                out.push(ESC);
            }
            utf8(out, c);
        }
        Func::CapsLock
        | Func::ScrollLock
        | Func::NumLock
        | Func::PrintScreen
        | Func::Pause
        | Func::MediaPlay
        | Func::MediaPause
        | Func::MediaPlayPause
        | Func::MediaStop
        | Func::MediaTrackNext
        | Func::MediaTrackPrevious
        | Func::VolumeDown
        | Func::VolumeUp
        | Func::VolumeMute
        | Func::Modifier(_) => {}
    }
}

/// ESC prefix for Alt on keys that send a single control byte.
/// Returns `false` when the key must send nothing.
fn alt_prefix(mods: Modifiers, modes: &KeyboardModes, out: &mut Vec<u8>) -> bool {
    if mods.intersects(NO_LEGACY) {
        return false;
    }
    if mods.contains(Modifiers::ALT) && modes.alt_sends_escape {
        out.push(ESC);
    }
    true
}

fn enter(mods: Modifiers, modes: &KeyboardModes, out: &mut Vec<u8>) {
    if mok_level(modes) >= 1 && !mok_mods(mods, modes).is_empty() {
        other_key(13, mods, out);
    } else if alt_prefix(mods, modes, out) {
        out.push(b'\r');
    }
}

fn tab(mods: Modifiers, modes: &KeyboardModes, out: &mut Vec<u8>) {
    // Shift+Tab is a key of its own (ISO_Left_Tab, `CSI Z`), so only other
    // modifiers make it a modified "other" key.
    if mok_level(modes) >= 1 && !(mok_mods(mods, modes) - Modifiers::SHIFT).is_empty() {
        other_key(9, mods, out);
        return;
    }
    if !alt_prefix(mods, modes, out) {
        return;
    }
    if mods.contains(Modifiers::SHIFT) {
        out.extend_from_slice(b"\x1b[Z");
    } else {
        out.push(b'\t');
    }
}

/// The byte Backspace sends: DEL, or BS with DECBKM; Ctrl inverts it.
pub(super) fn backspace_byte(mods: Modifiers, modes: &KeyboardModes) -> u8 {
    if modes.backarrow_sends_bs != mods.contains(Modifiers::CTRL) {
        0x08
    } else {
        0x7f
    }
}

fn backspace(mods: Modifiers, modes: &KeyboardModes, out: &mut Vec<u8>) {
    let byte = backspace_byte(mods, modes);
    // Ctrl is part of the byte, so only other modifiers count; level 1
    // never modifies Backspace.
    if mok_level(modes) >= 2 && !(mok_mods(mods, modes) - Modifiers::CTRL).is_empty() {
        other_key(u32::from(byte), mods, out);
    } else if alt_prefix(mods, modes, out) {
        out.push(byte);
    }
}

fn escape(mods: Modifiers, modes: &KeyboardModes, out: &mut Vec<u8>) {
    let s = mok_mods(mods, modes);
    let modified = match mok_level(modes) {
        0 => false,
        // Level 1 treats Escape like Ctrl+[: Ctrl and Shift keep it ESC.
        1 => !(s - (Modifiers::CTRL | Modifiers::SHIFT)).is_empty(),
        _ => !s.is_empty(),
    };
    if modified {
        other_key(27, mods, out);
    } else if alt_prefix(mods, modes, out) {
        out.push(ESC);
    }
}

/// Cursor-style keys: `CSI x` / `SS3 x` (DECCKM) / `CSI 1 ; m x`.
fn cursor(final_byte: u8, mods: Modifiers, modes: &KeyboardModes, out: &mut Vec<u8>) {
    if mods.is_empty() {
        if modes.app_cursor {
            ss3(out);
        } else {
            csi(out);
        }
    } else {
        csi(out);
        out.extend_from_slice(b"1;");
        decimal(out, param(mods));
    }
    out.push(final_byte);
}

/// `CSI n ~` / `CSI n ; m ~`.
fn tilde(n: u32, mods: Modifiers, out: &mut Vec<u8>) {
    csi(out);
    decimal(out, n);
    if !mods.is_empty() {
        out.push(b';');
        decimal(out, param(mods));
    }
    out.push(b'~');
}

/// F1–F4: `SS3 x` / `CSI 1 ; m x`.
fn pf_key(final_byte: u8, mods: Modifiers, out: &mut Vec<u8>) {
    if mods.is_empty() {
        ss3(out);
    } else {
        csi(out);
        out.extend_from_slice(b"1;");
        decimal(out, param(mods));
    }
    out.push(final_byte);
}

/// xterm's `CSI n ~` numbers for F5–F35.
fn xterm_fkey(n: u8) -> Option<u32> {
    Some(match n {
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        13 => 25,
        14 => 26,
        15 => 28,
        16 => 29,
        17 => 31,
        18 => 32,
        19 => 33,
        20 => 34,
        21..=35 => 42 + u32::from(n - 21),
        _ => return None,
    })
}

/// Whether keypad keys send application sequences: DECKPAM, unless Num Lock
/// is reported as on (xterm's `numLock` override).
fn app_keypad(ev: &KeyEvent, modes: &KeyboardModes) -> bool {
    modes.app_keypad && !ev.mods.contains(Modifiers::NUM_LOCK)
}

/// `SS3 x` / `ESC O m x` for application keypad keys.
fn keypad_app(final_byte: u8, mods: Modifiers, out: &mut Vec<u8>) {
    ss3(out);
    if !mods.is_empty() {
        decimal(out, param(mods));
    }
    out.push(final_byte);
}

fn keypad_final(kp: Kp) -> u8 {
    match kp {
        Kp::Digit(d) => b'p' + d,
        Kp::Decimal => b'n',
        Kp::Separator => b'l',
        Kp::Divide => b'o',
        Kp::Multiply => b'j',
        Kp::Subtract => b'm',
        Kp::Add => b'k',
        Kp::Equal => b'X',
        Kp::Enter => b'M',
        // Navigation keys never reach here.
        _ => b'?',
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use crate::key::{KeyLocation, Modifiers, NamedKey};
    use crate::modes::KeyboardModes;

    fn named(n: NamedKey) -> K {
        K::named(n)
    }

    /// The kitty spec's legacy letter table (generated by kitty's
    /// gen-key-constants.py) for plain, shift, alt, shift+alt, ctrl and
    /// ctrl+alt. Identical to xterm except for ``ctrl+` ``, where xterm (and
    /// we) send NUL and kitty sends the backtick.
    #[test]
    fn legacy_text_keys_match_kitty_table() {
        let keys = "`1234567890-=[]\\;',./abcdefghijklmnopqrstuvwxyz";
        let mut cases = Vec::new();
        for c in keys.chars() {
            let shifted = super::us_shifted(c);
            let ctrl: Vec<u8> = match c {
                '`' | '2' => vec![0],
                '3' | '[' => vec![0x1b],
                '4' | '\\' => vec![0x1c],
                '5' | ']' => vec![0x1d],
                '6' => vec![0x1e],
                '7' | '/' => vec![0x1f],
                '8' => vec![0x7f],
                'a'..='z' => vec![c as u8 - b'a' + 1],
                c => c.to_string().into_bytes(),
            };
            let s = |c: char| c.to_string().into_bytes();
            let esc = |mut v: Vec<u8>| {
                v.insert(0, 0x1b);
                v
            };
            cases.push((K::ch(c), s(c)));
            cases.push((K::ch(c).mods(S), s(shifted)));
            cases.push((K::ch(c).mods(A), esc(s(c))));
            cases.push((K::ch(c).mods(S | A), esc(s(shifted))));
            cases.push((K::ch(c).mods(C), ctrl.clone()));
            cases.push((K::ch(c).mods(C | A), esc(ctrl)));
        }
        let cases: Vec<(K, &[u8])> = cases.iter().map(|(k, v)| (k.clone(), &v[..])).collect();
        check(&legacy(), &cases);
    }

    #[test]
    fn legacy_ctrl_uses_shifted_character_like_xterm() {
        check(
            &legacy(),
            &[
                // ctrl+@, ctrl+^, ctrl+_ (emacs undo), ctrl+~, ctrl+{ ctrl+| ctrl+}
                (K::ch('2').mods(C | S), b"\x00"),
                (K::ch('6').mods(C | S), b"\x1e"),
                (K::ch('-').mods(C | S), b"\x1f"),
                (K::ch('`').mods(C | S), b"\x1e"),
                (K::ch('[').mods(C | S), b"\x1b"),
                (K::ch('\\').mods(C | S), b"\x1c"),
                (K::ch(']').mods(C | S), b"\x1d"),
                // Shifted letters map like their lowercase versions.
                (K::ch('a').mods(C | S), b"\x01"),
                (K::ch('i').mods(C | S), b"\t"),
                // xterm sends DEL for ctrl+? (on top of the X11 rules).
                (K::ch('/').mods(C | S), b"\x7f"),
                // No mapping: the character itself.
                (K::ch('3').mods(C | S), b"#"),
                (K::ch(';').mods(C | S), b":"),
                (K::ch('a').mods(C | S | A), b"\x1b\x01"),
            ],
        );
    }

    #[test]
    fn legacy_space() {
        // The kitty spec's C0 table row for Space.
        check(
            &legacy(),
            &[
                (K::ch(' '), b" "),
                (K::ch(' ').mods(C), b"\x00"),
                (K::ch(' ').mods(A), b"\x1b "),
                (K::ch(' ').mods(S), b" "),
                (K::ch(' ').mods(C | S), b"\x00"),
                (K::ch(' ').mods(A | S), b"\x1b "),
                (K::ch(' ').mods(C | A), b"\x1b\x00"),
                (K::ch(' ').mods(C | NUM | CAPS), b"\x00"),
            ],
        );
    }

    #[test]
    fn legacy_c0_table_from_kitty_spec() {
        // Enter, Escape, Backspace, Tab rows of the spec's "C0 controls"
        // table: none, ctrl, alt, shift, ctrl+shift, alt+shift, ctrl+alt.
        let rows: &[(NamedKey, [&[u8]; 7])] = &[
            (
                NamedKey::Enter,
                [b"\r", b"\r", b"\x1b\r", b"\r", b"\r", b"\x1b\r", b"\x1b\r"],
            ),
            (
                NamedKey::Escape,
                [
                    b"\x1b",
                    b"\x1b",
                    b"\x1b\x1b",
                    b"\x1b",
                    b"\x1b",
                    b"\x1b\x1b",
                    b"\x1b\x1b",
                ],
            ),
            (
                NamedKey::Backspace,
                [
                    b"\x7f",
                    b"\x08",
                    b"\x1b\x7f",
                    b"\x7f",
                    b"\x08",
                    b"\x1b\x7f",
                    b"\x1b\x08",
                ],
            ),
            (
                NamedKey::Tab,
                [
                    b"\t",
                    b"\t",
                    b"\x1b\t",
                    b"\x1b[Z",
                    b"\x1b[Z",
                    b"\x1b\x1b[Z",
                    b"\x1b\t",
                ],
            ),
        ];
        let combos = [NONE, C, A, S, C | S, A | S, C | A];
        let mut cases = Vec::new();
        for (key, want) in rows {
            for (mods, want) in combos.iter().zip(want) {
                cases.push((named(*key).mods(*mods), *want));
            }
        }
        check(&legacy(), &cases);
    }

    #[test]
    fn legacy_backspace_decbkm() {
        let modes = KeyboardModes {
            backarrow_sends_bs: true,
            ..legacy()
        };
        check(
            &modes,
            &[
                (named(NamedKey::Backspace), b"\x08"),
                (named(NamedKey::Backspace).mods(C), b"\x7f"),
                (named(NamedKey::Backspace).mods(A), b"\x1b\x08"),
            ],
        );
    }

    #[test]
    fn legacy_alt_without_escape_is_ignored() {
        let modes = KeyboardModes {
            alt_sends_escape: false,
            ..legacy()
        };
        check(
            &modes,
            &[
                (K::ch('a').mods(A), b"a"),
                // The composed text is sent when Alt does not escape.
                (K::ch('a').mods(A).text(Some("å")), "å".as_bytes()),
                (K::ch('a').mods(A | C), b"\x01"),
                (named(NamedKey::Enter).mods(A), b"\r"),
                (named(NamedKey::Backspace).mods(A), b"\x7f"),
            ],
        );
    }

    #[test]
    fn legacy_super_hyper_meta_send_nothing_for_text_keys() {
        let h = Modifiers::HYPER;
        let m = Modifiers::META;
        check(
            &legacy(),
            &[
                (K::ch('a').mods(SUP), b""),
                (K::ch('a').mods(SUP | S), b""),
                (K::ch('a').mods(h), b""),
                (K::ch('a').mods(m | C), b""),
                (named(NamedKey::Enter).mods(SUP), b""),
                (named(NamedKey::Backspace).mods(SUP), b""),
                (named(NamedKey::Tab).mods(SUP), b""),
                (named(NamedKey::Escape).mods(SUP), b""),
                // Cursor and function keys carry them in the parameter.
                (named(NamedKey::ArrowLeft).mods(SUP), b"\x1b[1;9D"),
                (named(NamedKey::F(5)).mods(h), b"\x1b[15;17~"),
                (named(NamedKey::PageUp).mods(m), b"\x1b[5;33~"),
            ],
        );
    }

    #[test]
    fn legacy_text_and_unicode() {
        check(
            &legacy(),
            &[
                // Text wins for plain and shifted keys (dead keys, AltGr, IME).
                (K::ch('e').text(Some("é")), "é".as_bytes()),
                (K::ch('q').text(Some("@")), b"@"),
                (K::bare('ą').text(Some("ą")), "ą".as_bytes()),
                (K::bare('ą').mods(S).text(Some("Ą")), "Ą".as_bytes()),
                // No text: the key (shifted) itself.
                (K::bare('a'), b"a"),
                (K::bare('a').mods(S), b"A"),
                (K::bare('ą').mods(S), "Ą".as_bytes()),
                // Caps Lock does not count as a modifier.
                (K::ch('a').mods(CAPS).text(Some("A")), b"A"),
                // Control characters in the text are never sent as text.
                (K::ch('a').text(Some("\u{1}")), b"a"),
                // Non-ASCII with Alt: ESC + the character.
                (K::bare('ą').mods(A), "\x1bą".as_bytes()),
            ],
        );
    }

    #[test]
    fn legacy_uses_base_layout_for_non_ascii_keys() {
        // Cyrillic layout: the key at US 'c' types 'с'.
        let es = || K::bare('с').text(Some("с")).base('c');
        check(
            &legacy(),
            &[
                (es(), "с".as_bytes()),
                (es().mods(C), b"\x03"),
                (es().mods(A), b"\x1bc"),
                (es().mods(C | A), b"\x1b\x03"),
                (es().mods(A | S).shifted(Some('С')), b"\x1bC"),
                // Cyrillic 'х' sits on US '['.
                (K::bare('х').base('[').mods(C), b"\x1b"),
                // No base layout: the character itself.
                (K::bare('ф').mods(C), "ф".as_bytes()),
            ],
        );
    }

    #[test]
    fn legacy_releases_send_nothing() {
        check(
            &legacy(),
            &[
                (K::ch('a').release(), b""),
                (named(NamedKey::Enter).release(), b""),
                (named(NamedKey::ArrowUp).release(), b""),
                (K::ch('a').repeat(), b"a"),
                (named(NamedKey::ArrowUp).repeat(), b"\x1b[A"),
            ],
        );
    }

    #[test]
    fn legacy_cursor_keys() {
        let app = KeyboardModes {
            app_cursor: true,
            ..legacy()
        };
        let keys = [
            (NamedKey::ArrowUp, b'A'),
            (NamedKey::ArrowDown, b'B'),
            (NamedKey::ArrowRight, b'C'),
            (NamedKey::ArrowLeft, b'D'),
            (NamedKey::End, b'F'),
            (NamedKey::Home, b'H'),
            (NamedKey::Begin, b'E'),
        ];
        for (key, fin) in keys {
            for location in [KeyLocation::Standard, KeyLocation::Numpad] {
                let k = || named(key).at(location);
                let f = fin as char;
                let normal = format!("\x1b[{f}");
                let ss3 = format!("\x1bO{f}");
                check(&legacy(), &[(k(), normal.as_bytes())]);
                check(&app, &[(k(), ss3.as_bytes())]);
                for (mods, m) in [(S, 2), (A, 3), (S | A, 4), (C, 5), (C | S, 6), (C | A, 7)] {
                    let modified = format!("\x1b[1;{m}{f}");
                    check(&legacy(), &[(k().mods(mods), modified.as_bytes())]);
                    // DECCKM does not apply with modifiers.
                    check(&app, &[(k().mods(mods), modified.as_bytes())]);
                }
                // Lock states are not encoded.
                check(&legacy(), &[(k().mods(NUM | CAPS), normal.as_bytes())]);
            }
        }
    }

    #[test]
    fn legacy_editing_keys() {
        let keys = [
            (NamedKey::Insert, 2),
            (NamedKey::Delete, 3),
            (NamedKey::PageUp, 5),
            (NamedKey::PageDown, 6),
            (NamedKey::ContextMenu, 29),
        ];
        for (key, n) in keys {
            let plain = format!("\x1b[{n}~");
            let ctrl = format!("\x1b[{n};5~");
            let all = format!("\x1b[{n};16~");
            check(
                &legacy(),
                &[
                    (named(key), plain.as_bytes()),
                    (named(key).numpad(), plain.as_bytes()),
                    (named(key).mods(C), ctrl.as_bytes()),
                    (named(key).mods(S | A | C | SUP), all.as_bytes()),
                ],
            );
        }
    }

    #[test]
    fn legacy_function_keys() {
        check(
            &legacy(),
            &[
                (named(NamedKey::F(1)), b"\x1bOP"),
                (named(NamedKey::F(2)), b"\x1bOQ"),
                (named(NamedKey::F(3)), b"\x1bOR"),
                (named(NamedKey::F(4)), b"\x1bOS"),
                (named(NamedKey::F(1)).mods(S), b"\x1b[1;2P"),
                (named(NamedKey::F(2)).mods(C), b"\x1b[1;5Q"),
                // xterm-256color's kf15 is \E[1;2R.
                (named(NamedKey::F(3)).mods(S), b"\x1b[1;2R"),
                (named(NamedKey::F(4)).mods(A), b"\x1b[1;3S"),
                (named(NamedKey::F(5)), b"\x1b[15~"),
                (named(NamedKey::F(6)), b"\x1b[17~"),
                (named(NamedKey::F(7)), b"\x1b[18~"),
                (named(NamedKey::F(8)), b"\x1b[19~"),
                (named(NamedKey::F(9)), b"\x1b[20~"),
                (named(NamedKey::F(10)), b"\x1b[21~"),
                (named(NamedKey::F(11)), b"\x1b[23~"),
                (named(NamedKey::F(12)), b"\x1b[24~"),
                (named(NamedKey::F(13)), b"\x1b[25~"),
                (named(NamedKey::F(14)), b"\x1b[26~"),
                (named(NamedKey::F(15)), b"\x1b[28~"),
                (named(NamedKey::F(16)), b"\x1b[29~"),
                (named(NamedKey::F(17)), b"\x1b[31~"),
                (named(NamedKey::F(18)), b"\x1b[32~"),
                (named(NamedKey::F(19)), b"\x1b[33~"),
                (named(NamedKey::F(20)), b"\x1b[34~"),
                (named(NamedKey::F(21)), b"\x1b[42~"),
                (named(NamedKey::F(35)), b"\x1b[56~"),
                (named(NamedKey::F(5)).mods(S), b"\x1b[15;2~"),
                (named(NamedKey::F(12)).mods(C | S), b"\x1b[24;6~"),
                (named(NamedKey::F(1)).mods(CAPS), b"\x1bOP"),
            ],
        );
    }

    #[test]
    fn legacy_keys_without_encoding_send_nothing() {
        for key in [
            NamedKey::CapsLock,
            NamedKey::ScrollLock,
            NamedKey::NumLock,
            NamedKey::PrintScreen,
            NamedKey::Pause,
            NamedKey::Shift,
            NamedKey::Control,
            NamedKey::Alt,
            NamedKey::Super,
            NamedKey::Hyper,
            NamedKey::Meta,
            NamedKey::IsoLevel3Shift,
            NamedKey::IsoLevel5Shift,
            NamedKey::MediaPlay,
            NamedKey::MediaPause,
            NamedKey::MediaPlayPause,
            NamedKey::MediaStop,
            NamedKey::MediaTrackNext,
            NamedKey::MediaTrackPrevious,
            NamedKey::AudioVolumeDown,
            NamedKey::AudioVolumeUp,
            NamedKey::AudioVolumeMute,
            NamedKey::F(0),
            NamedKey::F(36),
        ] {
            check(&legacy(), &[(named(key), b""), (named(key).mods(C), b"")]);
        }
    }

    #[test]
    fn legacy_keypad_numeric() {
        let kp = |c: char| K::ch(c).numpad();
        check(
            &legacy(),
            &[
                (kp('0'), b"0"),
                (kp('5'), b"5"),
                (kp('9'), b"9"),
                (kp('.'), b"."),
                (kp(','), b","),
                (kp('/'), b"/"),
                (kp('*'), b"*"),
                (kp('-'), b"-"),
                (kp('+'), b"+"),
                (kp('='), b"="),
                (named(NamedKey::Enter).numpad(), b"\r"),
                (named(NamedKey::Enter).numpad().mods(A), b"\x1b\r"),
                // xterm ignores Ctrl and Shift on keypad characters.
                (kp('5').mods(C), b"5"),
                (kp('+').mods(S), b"+"),
                (kp('5').mods(A), b"\x1b5"),
                (kp('5').mods(SUP), b""),
            ],
        );
    }

    #[test]
    fn legacy_keypad_application_mode() {
        let app = KeyboardModes {
            app_keypad: true,
            ..legacy()
        };
        let kp = |c: char| K::ch(c).numpad();
        let mut cases: Vec<(K, Vec<u8>)> = Vec::new();
        for (i, c) in "0123456789".chars().enumerate() {
            cases.push((
                kp(c),
                format!("\x1bO{}", (b'p' + i as u8) as char).into_bytes(),
            ));
        }
        for (c, f) in [
            ('.', 'n'),
            (',', 'l'),
            ('/', 'o'),
            ('*', 'j'),
            ('-', 'm'),
            ('+', 'k'),
            ('=', 'X'),
        ] {
            cases.push((kp(c), format!("\x1bO{f}").into_bytes()));
        }
        cases.push((named(NamedKey::Enter).numpad(), b"\x1bOM".to_vec()));
        cases.push((named(NamedKey::Enter).numpad().mods(C), b"\x1bO5M".to_vec()));
        cases.push((kp('1').mods(S), b"\x1bO2q".to_vec()));
        // Num Lock reported as on overrides application mode (xterm numLock).
        cases.push((kp('1').mods(NUM), b"1".to_vec()));
        cases.push((named(NamedKey::Enter).numpad().mods(NUM), b"\r".to_vec()));
        // The main Enter key and digits are unaffected.
        cases.push((named(NamedKey::Enter), b"\r".to_vec()));
        cases.push((K::ch('1'), b"1".to_vec()));
        // Keypad navigation keys behave like the editing keys.
        cases.push((named(NamedKey::Home).numpad(), b"\x1b[H".to_vec()));
        cases.push((named(NamedKey::PageUp).numpad(), b"\x1b[5~".to_vec()));
        let cases: Vec<(K, &[u8])> = cases.iter().map(|(k, v)| (k.clone(), &v[..])).collect();
        check(&app, &cases);
    }

    fn mok(level: u8) -> KeyboardModes {
        KeyboardModes {
            modify_other_keys: level,
            ..legacy()
        }
    }

    #[test]
    fn modify_other_keys_with_alt_sending_escape() {
        // Alt is the ESC prefix, so it does not make a key "modified"; when
        // other modifiers do, Alt still shows in the parameter.
        for level in [1, 2] {
            check(
                &mok(level),
                &[
                    (K::ch('a').mods(A), b"\x1ba"),
                    (K::ch('1').mods(A), b"\x1b1"),
                    (K::ch('1').mods(C | A), b"\x1b[27;7;49~"),
                    (named(NamedKey::Enter).mods(A), b"\x1b\r"),
                    (named(NamedKey::Enter).mods(C | A), b"\x1b[27;7;13~"),
                    (named(NamedKey::Escape).mods(A), b"\x1b\x1b"),
                    (named(NamedKey::Tab).mods(A), b"\x1b\t"),
                    (named(NamedKey::Tab).mods(A | S), b"\x1b\x1b[Z"),
                    (named(NamedKey::Backspace).mods(A), b"\x1b\x7f"),
                ],
            );
        }
        check(
            &mok(1),
            &[
                (K::ch('a').mods(C | A), b"\x1b\x01"),
                (named(NamedKey::Escape).mods(C | A), b"\x1b\x1b"),
            ],
        );
        check(
            &mok(2),
            &[
                (K::ch('a').mods(C | A), b"\x1b[27;7;97~"),
                (named(NamedKey::Escape).mods(C | A), b"\x1b[27;7;27~"),
            ],
        );
    }

    #[test]
    fn modify_other_keys_tab_and_backspace() {
        check(
            &mok(1),
            &[
                (named(NamedKey::Tab), b"\t"),
                (named(NamedKey::Tab).mods(S), b"\x1b[Z"),
                (named(NamedKey::Tab).mods(C), b"\x1b[27;5;9~"),
                (named(NamedKey::Tab).mods(C | S), b"\x1b[27;6;9~"),
                // Level 1 never modifies Backspace.
                (named(NamedKey::Backspace).mods(S), b"\x7f"),
                (named(NamedKey::Backspace).mods(C), b"\x08"),
                (named(NamedKey::Backspace).mods(C | S), b"\x08"),
            ],
        );
        check(
            &mok(2),
            &[
                (named(NamedKey::Tab).mods(S), b"\x1b[Z"),
                (named(NamedKey::Tab).mods(C | S), b"\x1b[27;6;9~"),
                (named(NamedKey::Backspace), b"\x7f"),
                // Ctrl is already in the byte.
                (named(NamedKey::Backspace).mods(C), b"\x08"),
                (named(NamedKey::Backspace).mods(S), b"\x1b[27;2;127~"),
                (named(NamedKey::Backspace).mods(C | S), b"\x1b[27;6;8~"),
            ],
        );
        let bs = KeyboardModes {
            backarrow_sends_bs: true,
            ..mok(2)
        };
        check(
            &bs,
            &[
                (named(NamedKey::Backspace).mods(S), b"\x1b[27;2;8~"),
                (named(NamedKey::Backspace).mods(C), b"\x7f"),
                (named(NamedKey::Backspace).mods(C | S), b"\x1b[27;6;127~"),
            ],
        );
    }

    #[test]
    fn modify_other_keys_super_and_levels() {
        // Super has no legacy encoding but is reported by modifyOtherKeys.
        for level in [1, 2, 3, 255] {
            check(
                &mok(level),
                &[
                    (K::ch('a').mods(SUP), b"\x1b[27;9;97~"),
                    (K::ch('a').mods(SUP | C), b"\x1b[27;13;97~"),
                    (named(NamedKey::Enter).mods(SUP), b"\x1b[27;9;13~"),
                ],
            );
        }
        // Levels above 2 behave like 2.
        check(&mok(3), &[(K::ch('a').mods(C), b"\x1b[27;5;97~")]);
        check(&mok(1), &[(K::ch('a').mods(C), b"\x01")]);
    }

    #[test]
    fn modify_other_keys_leave_other_keys_alone() {
        let app_keypad = KeyboardModes {
            app_keypad: true,
            ..mok(2)
        };
        check(
            &mok(2),
            &[
                (named(NamedKey::ArrowUp).mods(C), b"\x1b[1;5A"),
                (named(NamedKey::F(5)).mods(S), b"\x1b[15;2~"),
                (named(NamedKey::Delete).mods(C), b"\x1b[3;5~"),
                (K::ch('5').numpad().mods(C), b"5"),
                (K::ch('a').release(), b""),
            ],
        );
        check(&app_keypad, &[(K::ch('5').numpad().mods(C), b"\x1bO5u")]);
    }

    #[test]
    fn modify_other_keys_non_ascii() {
        let pl = || K::bare('ą').text(Some("ą")).base('a');
        let ru = || K::bare('с').text(Some("с")).base('c');
        check(
            &mok(2),
            &[
                // Typed text is never replaced by the US-layout key.
                (pl(), "ą".as_bytes()),
                (pl().mods(S).text(Some("Ą")), "Ą".as_bytes()),
                // Shortcuts use the US-layout key.
                (ru().mods(C), b"\x1b[27;5;99~"),
                (ru().mods(C | S).shifted(Some('С')), b"\x1b[27;6;67~"),
                // Without a base layout key, the character's code point.
                (K::bare('ф').mods(C), b"\x1b[27;5;1092~"),
            ],
        );
        check(&mok(1), &[(ru().mods(C), b"\x03")]);
    }
}
