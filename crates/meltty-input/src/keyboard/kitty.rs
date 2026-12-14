//! The kitty keyboard protocol, used when a kitty flag that changes the
//! encoding (disambiguate, report event types or report all keys) is set.
//! See <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>.

use super::{Func, Kind, Kp, ModKey, printable_text, uppercase};
use crate::key::{KeyEvent, KeyState, Modifiers};
use crate::modes::{KeyboardModes, KittyKeyboardFlags};
use crate::write::{ESC, csi, decimal, decimal_len, is_control, utf8};

/// Longest sequence sent, trailer included. Associated text is cut short
/// (at a code point) to fit, like kitty does.
pub(super) const MAX_SEQUENCE: usize = 128;

/// The lock modifiers.
const LOCKS: Modifiers = Modifiers::CAPS_LOCK.union(Modifiers::NUM_LOCK);

/// Whether the kitty encoder handles keys under these flags. Report
/// alternate keys and report associated text alone do not change the
/// encoding (the latter is undefined without report all keys), so legacy
/// encoding applies.
pub(super) fn active(flags: KittyKeyboardFlags) -> bool {
    flags.intersects(
        KittyKeyboardFlags::DISAMBIGUATE_ESCAPE_CODES
            | KittyKeyboardFlags::REPORT_EVENT_TYPES
            | KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES,
    )
}

/// The active flags, decoded.
#[derive(Debug, Clone, Copy)]
struct Flags {
    disambiguate: bool,
    events: bool,
    alternates: bool,
    all_keys: bool,
    text: bool,
}

impl Flags {
    fn new(flags: KittyKeyboardFlags) -> Flags {
        let all_keys = flags.contains(KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES);
        Flags {
            disambiguate: flags.contains(KittyKeyboardFlags::DISAMBIGUATE_ESCAPE_CODES),
            events: flags.contains(KittyKeyboardFlags::REPORT_EVENT_TYPES),
            alternates: flags.contains(KittyKeyboardFlags::REPORT_ALTERNATE_KEYS),
            all_keys,
            text: all_keys && flags.contains(KittyKeyboardFlags::REPORT_ASSOCIATED_TEXT),
        }
    }
}

/// The fields of a `CSI … u` style sequence.
struct Sequence<'a> {
    key: u32,
    shifted: Option<char>,
    base: Option<char>,
    mods: Modifiers,
    /// The event type, when it is reported.
    event: Option<KeyState>,
    text: Option<&'a str>,
    trailer: u8,
}

pub(super) fn encode(ev: &KeyEvent, kind: Kind, modes: &KeyboardModes, out: &mut Vec<u8>) {
    let flags = Flags::new(modes.kitty);
    let mut kind = kind;
    if let Kind::Func(f) = kind
        && is_modifier(f)
        && !flags.all_keys
    {
        return;
    }
    // Text producing keys: printable text, no modifiers but Shift and locks.
    let text = printable_text(ev).filter(|_| (ev.mods.bindable() - Modifiers::SHIFT).is_empty());
    if !flags.disambiguate
        && !flags.all_keys
        && let Kind::Func(Func::Kp(kp)) = kind
    {
        kind = normal_key(kp);
    }
    if !flags.all_keys
        && let Some(text) = text
        && ev.state != KeyState::Release
    {
        out.extend_from_slice(text.as_bytes());
        return;
    }
    if ev.state == KeyState::Release && !flags.events {
        return;
    }
    let mut mods = ev.mods;
    if let Kind::Func(Func::Modifier(m)) = kind
        && ev.state != KeyState::Release
    {
        mods |= modifier_bit(m);
    }
    let e = Event {
        ev,
        mods,
        event: (flags.events && ev.state != KeyState::Press).then_some(ev.state),
        // Kitty sends no text with releases.
        text: text.filter(|_| flags.text && ev.state != KeyState::Release),
        flags,
        backarrow_sends_bs: modes.backarrow_sends_bs,
    };
    match kind {
        Kind::Text(key) => text_key(&e, key, out),
        Kind::Func(f) => func_key(&e, f, out),
    }
}

/// A key event being encoded.
struct Event<'a> {
    ev: &'a KeyEvent,
    /// All modifiers, locks included.
    mods: Modifiers,
    /// The event type, when it is reported (never for presses).
    event: Option<KeyState>,
    /// The associated text, when it is reported.
    text: Option<&'a str>,
    flags: Flags,
    backarrow_sends_bs: bool,
}

fn text_key(e: &Event<'_>, key: char, out: &mut Vec<u8>) {
    let (flags, mods) = (e.flags, e.mods);
    let shift = mods.contains(Modifiers::SHIFT);
    let shifted =
        e.ev.shifted
            .or_else(|| Some(uppercase(key)))
            .filter(|&s| s != key && !is_control(s));
    let base = e.ev.base_layout.filter(|&b| b != key && !is_control(b));
    let alternates = flags.alternates && ((shift && shifted.is_some()) || base.is_some());
    if e.event.is_none() && !alternates && e.text.is_none() {
        if mods.is_empty() && !flags.all_keys {
            utf8(out, key);
            return;
        }
        if !flags.disambiguate && !flags.all_keys && legacy_text(key, shifted, base, mods, out) {
            return;
        }
    }
    let seq = Sequence {
        key: u32::from(key),
        shifted: shifted.filter(|_| alternates && shift),
        base: base.filter(|_| alternates),
        mods,
        event: e.event,
        text: e.text,
        trailer: b'u',
    };
    sequence(&seq, out);
}

fn func_key(e: &Event<'_>, f: Func, out: &mut Vec<u8>) {
    let (flags, mods, state) = (e.flags, e.mods, e.ev.state);
    if mods.is_empty() && f == Func::Escape && !flags.disambiguate && !flags.all_keys {
        // Report event types alone keeps Escape presses as ESC. Kitty also
        // sends ESC for the release; we report it as `CSI 27;1:3u` so that
        // a release cannot be mistaken for a second press.
        if state != KeyState::Release {
            out.push(ESC);
            return;
        }
    }
    // Enter, Tab and Backspace stay legacy unless all keys are reported, so
    // that `reset` can be typed after a program left the mode on.
    if (mods - LOCKS).is_empty() && !flags.all_keys {
        let byte = match f {
            Func::Enter => Some(b'\r'),
            Func::Tab => Some(b'\t'),
            Func::Backspace if e.backarrow_sends_bs => Some(0x08),
            Func::Backspace => Some(0x7f),
            _ => None,
        };
        if let Some(byte) = byte {
            if state != KeyState::Release {
                out.push(byte);
            }
            return;
        }
    }
    let Some((key, trailer)) = func_code(f) else {
        return;
    };
    let seq = Sequence {
        key,
        shifted: None,
        base: None,
        mods,
        event: e.event,
        text: e.text,
        trailer,
    };
    sequence(&seq, out);
}

/// Write `CSI key[:shifted[:base]] [; mods[:event] [; text]] trailer`.
fn sequence(seq: &Sequence<'_>, out: &mut Vec<u8>) {
    let start = out.len();
    let alternates = seq.shifted.is_some() || seq.base.is_some();
    let has_mods = !seq.mods.is_empty() || seq.event.is_some();
    let has_text = seq.text.is_some();
    csi(out);
    if seq.key != 1 || alternates || has_mods || has_text {
        decimal(out, seq.key);
    }
    if alternates {
        out.push(b':');
        if let Some(s) = seq.shifted {
            decimal(out, u32::from(s));
        }
        if let Some(b) = seq.base {
            out.push(b':');
            decimal(out, u32::from(b));
        }
    }
    if has_mods || has_text {
        out.push(b';');
        if has_mods {
            decimal(out, 1 + u32::from(seq.mods.bits()));
        }
        if let Some(state) = seq.event {
            out.push(b':');
            out.push(match state {
                KeyState::Press => b'1',
                KeyState::Repeat => b'2',
                KeyState::Release => b'3',
            });
        }
    }
    if let Some(text) = seq.text {
        let mut sep = b';';
        for c in text.chars() {
            let cp = u32::from(c);
            // Room for the separator, the number and the trailer.
            if out.len() - start + 1 + decimal_len(cp) + 1 > MAX_SEQUENCE {
                break;
            }
            out.push(sep);
            decimal(out, cp);
            sep = b':';
        }
        if sep == b';' {
            // Nothing fitted: keep the field structure valid.
            out.push(b';');
        }
    }
    out.push(seq.trailer);
}

/// Write a text-only event (key number 0) for committed IME text, split
/// into as many sequences as needed. Control characters are skipped.
pub(super) fn text_event(text: &str, out: &mut Vec<u8>) {
    let mut chars = text.chars().filter(|&c| !is_control(c)).peekable();
    while chars.peek().is_some() {
        let start = out.len();
        out.extend_from_slice(b"\x1b[0;");
        let mut sep = b';';
        while let Some(&c) = chars.peek() {
            let cp = u32::from(c);
            if out.len() - start + 1 + decimal_len(cp) + 1 > MAX_SEQUENCE {
                break;
            }
            out.push(sep);
            decimal(out, cp);
            sep = b':';
            chars.next();
        }
        out.push(b'u');
        if sep == b';' {
            // Cannot happen (any code point fits), but never loop forever.
            out.truncate(start);
            break;
        }
    }
}

/// Kitty's legacy encoding of text keys with modifiers, used under report
/// event types alone. Returns whether anything was written.
fn legacy_text(
    key: char,
    shifted: Option<char>,
    base: Option<char>,
    mods: Modifiers,
    out: &mut Vec<u8>,
) -> bool {
    if (is_legacy_ascii(key) || shifted.is_some_and(is_legacy_ascii))
        && legacy_ascii(key, shifted, mods, out)
    {
        return true;
    }
    // Shortcuts on non-Latin layouts: the US-layout key at the same place.
    let base_mods = Modifiers::CTRL | Modifiers::ALT;
    match base {
        Some(base)
            if !mods.is_empty()
                && (mods - base_mods).is_empty()
                && !is_legacy_ascii(key)
                && is_legacy_ascii(base) =>
        {
            legacy_ascii(base, None, mods, out)
        }
        _ => false,
    }
}

/// The spec's legacy algorithm: Shift, Alt, Ctrl, Shift+Alt and Ctrl+Alt
/// (plus Ctrl+Shift+Space) have legacy encodings, other combinations none.
fn legacy_ascii(key: char, shifted: Option<char>, mods: Modifiers, out: &mut Vec<u8>) -> bool {
    let ctrl = Modifiers::CTRL;
    let alt = Modifiers::ALT;
    let shift = Modifiers::SHIFT;
    let shifted = shifted.unwrap_or(key);
    let (esc, c) = if mods == shift {
        (false, shifted)
    } else if mods == alt {
        (true, key)
    } else if mods == shift | alt {
        (true, shifted)
    } else if mods == ctrl {
        (false, kitty_ctrl(key))
    } else if mods == ctrl | alt {
        (true, kitty_ctrl(key))
    } else if key == ' ' && mods == ctrl | shift {
        (false, '\0')
    } else {
        return false;
    };
    if esc {
        out.push(ESC);
    }
    utf8(out, c);
    true
}

/// The characters kitty's legacy mode encodes with modifiers.
fn is_legacy_ascii(c: char) -> bool {
    c.is_ascii_lowercase()
        || c.is_ascii_digit()
        || "!@#$%^&*()`~-_=+[{]}\\|;:'\",<.>/? ".contains(c)
}

/// Kitty's Control mapping (unlike X11, no mapping for uppercase letters,
/// `` ` ``, `{`, `|` and `}`).
fn kitty_ctrl(c: char) -> char {
    let byte = match c {
        ' ' | '2' | '@' => 0,
        '3' | '[' => 27,
        '4' | '\\' => 28,
        '5' | ']' => 29,
        '6' | '^' | '~' => 30,
        '7' | '/' | '_' => 31,
        '8' | '?' => 127,
        // ASCII lowercase, so the cast cannot truncate.
        'a'..='z' => c as u8 - b'a' + 1,
        c => return c,
    };
    char::from(byte)
}

fn is_modifier(f: Func) -> bool {
    matches!(
        f,
        Func::Modifier(_) | Func::CapsLock | Func::NumLock | Func::ScrollLock
    )
}

fn modifier_bit(m: ModKey) -> Modifiers {
    match m {
        ModKey::Shift { .. } => Modifiers::SHIFT,
        ModKey::Control { .. } => Modifiers::CTRL,
        ModKey::Alt { .. } => Modifiers::ALT,
        ModKey::Super { .. } => Modifiers::SUPER,
        ModKey::Hyper { .. } => Modifiers::HYPER,
        ModKey::Meta { .. } => Modifiers::META,
        ModKey::IsoLevel3Shift | ModKey::IsoLevel5Shift => Modifiers::empty(),
    }
}

/// Keypad keys as the main keyboard keys, when keypad keys are not
/// disambiguated. Keypad Begin and the separator have no counterpart.
fn normal_key(kp: Kp) -> Kind {
    match kp {
        Kp::Enter => Kind::Func(Func::Enter),
        Kp::Left => Kind::Func(Func::Left),
        Kp::Right => Kind::Func(Func::Right),
        Kp::Up => Kind::Func(Func::Up),
        Kp::Down => Kind::Func(Func::Down),
        Kp::PageUp => Kind::Func(Func::PageUp),
        Kp::PageDown => Kind::Func(Func::PageDown),
        Kp::Home => Kind::Func(Func::Home),
        Kp::End => Kind::Func(Func::End),
        Kp::Insert => Kind::Func(Func::Insert),
        Kp::Delete => Kind::Func(Func::Delete),
        Kp::Separator => Kind::Func(Func::Kp(Kp::Separator)),
        kp => match kp.char() {
            Some(c) => Kind::Text(c),
            None => Kind::Func(Func::Kp(kp)),
        },
    }
}

/// The key number and trailer of a functional key.
fn func_code(f: Func) -> Option<(u32, u8)> {
    Some(match f {
        Func::Escape => (27, b'u'),
        Func::Enter => (13, b'u'),
        Func::Tab => (9, b'u'),
        Func::Backspace => (127, b'u'),
        Func::Insert => (2, b'~'),
        Func::Delete => (3, b'~'),
        Func::Left => (1, b'D'),
        Func::Right => (1, b'C'),
        Func::Up => (1, b'A'),
        Func::Down => (1, b'B'),
        Func::PageUp => (5, b'~'),
        Func::PageDown => (6, b'~'),
        Func::Home => (1, b'H'),
        Func::End => (1, b'F'),
        Func::Begin => (1, b'E'),
        Func::F(1) => (1, b'P'),
        Func::F(2) => (1, b'Q'),
        Func::F(3) => (13, b'~'),
        Func::F(4) => (1, b'S'),
        Func::F(5) => (15, b'~'),
        Func::F(6) => (17, b'~'),
        Func::F(7) => (18, b'~'),
        Func::F(8) => (19, b'~'),
        Func::F(9) => (20, b'~'),
        Func::F(10) => (21, b'~'),
        Func::F(11) => (23, b'~'),
        Func::F(12) => (24, b'~'),
        Func::F(n @ 13..=35) => (57376 + u32::from(n - 13), b'u'),
        Func::F(_) => return None,
        Func::CapsLock => (57358, b'u'),
        Func::ScrollLock => (57359, b'u'),
        Func::NumLock => (57360, b'u'),
        Func::PrintScreen => (57361, b'u'),
        Func::Pause => (57362, b'u'),
        Func::Menu => (57363, b'u'),
        Func::Kp(kp) => (
            match kp {
                Kp::Digit(d) => 57399 + u32::from(d),
                Kp::Decimal => 57409,
                Kp::Divide => 57410,
                Kp::Multiply => 57411,
                Kp::Subtract => 57412,
                Kp::Add => 57413,
                Kp::Enter => 57414,
                Kp::Equal => 57415,
                Kp::Separator => 57416,
                Kp::Left => 57417,
                Kp::Right => 57418,
                Kp::Up => 57419,
                Kp::Down => 57420,
                Kp::PageUp => 57421,
                Kp::PageDown => 57422,
                Kp::Home => 57423,
                Kp::End => 57424,
                Kp::Insert => 57425,
                Kp::Delete => 57426,
            },
            b'u',
        ),
        Func::MediaPlay => (57428, b'u'),
        Func::MediaPause => (57429, b'u'),
        Func::MediaPlayPause => (57430, b'u'),
        Func::MediaStop => (57432, b'u'),
        Func::MediaTrackNext => (57435, b'u'),
        Func::MediaTrackPrevious => (57436, b'u'),
        Func::VolumeDown => (57438, b'u'),
        Func::VolumeUp => (57439, b'u'),
        Func::VolumeMute => (57440, b'u'),
        Func::Modifier(m) => (
            match m {
                ModKey::Shift { right } => 57441 + 6 * u32::from(right),
                ModKey::Control { right } => 57442 + 6 * u32::from(right),
                ModKey::Alt { right } => 57443 + 6 * u32::from(right),
                ModKey::Super { right } => 57444 + 6 * u32::from(right),
                ModKey::Hyper { right } => 57445 + 6 * u32::from(right),
                ModKey::Meta { right } => 57446 + 6 * u32::from(right),
                ModKey::IsoLevel3Shift => 57453,
                ModKey::IsoLevel5Shift => 57454,
            },
            b'u',
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::MAX_SEQUENCE;
    use crate::key::{KeyLocation, Modifiers, NamedKey};
    use crate::keyboard::encode_text;
    use crate::modes::KeyboardModes;

    fn named(n: NamedKey) -> K {
        K::named(n)
    }

    const H: Modifiers = Modifiers::HYPER;
    const M: Modifiers = Modifiers::META;

    #[test]
    fn disambiguate() {
        // From the kitty spec and its test suite.
        check(
            &kitty(0b1),
            &[
                (K::ch('a'), b"a"),
                (K::ch('a').mods(S), b"A"),
                (named(NamedKey::Escape), b"\x1b[27u"),
                (named(NamedKey::Escape).mods(A), b"\x1b[27;3u"),
                (named(NamedKey::Enter), b"\r"),
                (named(NamedKey::Enter).mods(S), b"\x1b[13;2u"),
                (named(NamedKey::Tab), b"\t"),
                (named(NamedKey::Tab).mods(S), b"\x1b[9;2u"),
                (named(NamedKey::Backspace), b"\x7f"),
                (named(NamedKey::Backspace).mods(C), b"\x1b[127;5u"),
                (K::ch('a').mods(C), b"\x1b[97;5u"),
                (K::ch('a').mods(A), b"\x1b[97;3u"),
                (K::ch('a').mods(C | S), b"\x1b[97;6u"),
                (K::ch('a').mods(A | S), b"\x1b[97;4u"),
                (K::ch('a').mods(SUP), b"\x1b[97;9u"),
                (K::ch('a').mods(H | M), b"\x1b[97;49u"),
                (K::ch(' ').mods(C), b"\x1b[32;5u"),
                (K::ch('i').mods(C), b"\x1b[105;5u"),
                (K::ch('[').mods(C), b"\x1b[91;5u"),
                (named(NamedKey::ArrowUp), b"\x1b[A"),
                (named(NamedKey::ArrowUp).mods(C), b"\x1b[1;5A"),
                (named(NamedKey::Home), b"\x1b[H"),
                (named(NamedKey::End).mods(S), b"\x1b[1;2F"),
                (named(NamedKey::Begin), b"\x1b[E"),
                (named(NamedKey::Begin).mods(C), b"\x1b[1;5E"),
                (named(NamedKey::Insert), b"\x1b[2~"),
                (named(NamedKey::Delete).mods(C), b"\x1b[3;5~"),
                (named(NamedKey::PageUp), b"\x1b[5~"),
                (named(NamedKey::PageDown).mods(A), b"\x1b[6;3~"),
                (named(NamedKey::F(1)), b"\x1b[P"),
                (named(NamedKey::F(1)).mods(S), b"\x1b[1;2P"),
                (named(NamedKey::F(2)), b"\x1b[Q"),
                (named(NamedKey::F(3)), b"\x1b[13~"),
                (named(NamedKey::F(4)), b"\x1b[S"),
                (named(NamedKey::F(5)), b"\x1b[15~"),
                (named(NamedKey::F(12)).mods(C), b"\x1b[24;5~"),
                (named(NamedKey::F(13)), b"\x1b[57376u"),
                (named(NamedKey::F(35)), b"\x1b[57398u"),
                (named(NamedKey::ContextMenu), b"\x1b[57363u"),
                (named(NamedKey::PrintScreen), b"\x1b[57361u"),
                (named(NamedKey::Pause), b"\x1b[57362u"),
                (named(NamedKey::MediaPlayPause), b"\x1b[57430u"),
                (named(NamedKey::AudioVolumeUp).mods(S), b"\x1b[57439;2u"),
                // Keypad keys are disambiguated; with text, the text is sent.
                (named(NamedKey::PageUp).numpad(), b"\x1b[57421u"),
                (named(NamedKey::PageUp).numpad().mods(C), b"\x1b[57421;5u"),
                (named(NamedKey::Enter).numpad(), b"\x1b[57414u"),
                (K::bare('0').numpad(), b"\x1b[57399u"),
                (K::bare('0').numpad().mods(C), b"\x1b[57399;5u"),
                (K::ch('0').numpad(), b"0"),
                (K::ch('0').numpad().mods(C), b"\x1b[57399;5u"),
                (K::ch('*').numpad().mods(C), b"\x1b[57411;5u"),
                // Modifier and lock keys are not reported, nor releases.
                (named(NamedKey::Shift).mods(S), b""),
                (named(NamedKey::CapsLock), b""),
                (K::ch('a').release(), b""),
                (named(NamedKey::Escape).release(), b""),
                // Repeats are presses.
                (named(NamedKey::Escape).repeat(), b"\x1b[27u"),
            ],
        );
    }

    #[test]
    fn disambiguate_ignores_legacy_modes() {
        let modes = KeyboardModes {
            app_cursor: true,
            app_keypad: true,
            modify_other_keys: 2,
            ..kitty(0b1)
        };
        check(
            &modes,
            &[
                (named(NamedKey::ArrowUp), b"\x1b[A"),
                (named(NamedKey::F(1)), b"\x1b[P"),
                (K::ch('5').numpad(), b"5"),
                (K::ch('a').mods(C), b"\x1b[97;5u"),
            ],
        );
    }

    #[test]
    fn lock_modifiers() {
        check(
            &kitty(0b1),
            &[
                // Text producing keys ignore the locks...
                (K::ch('a').mods(CAPS).text(Some("A")), b"A"),
                (K::ch('1').numpad().mods(NUM), b"1"),
                (named(NamedKey::Enter).mods(NUM | CAPS), b"\r"),
                // ...other keys report them.
                (K::ch('a').mods(C | CAPS), b"\x1b[97;69u"),
                (named(NamedKey::ArrowUp).mods(NUM), b"\x1b[1;129A"),
                (named(NamedKey::Escape).mods(CAPS), b"\x1b[27;65u"),
            ],
        );
        check(
            &kitty(0b11),
            &[
                (named(NamedKey::Enter).mods(NUM | CAPS), b"\r"),
                (named(NamedKey::Enter).mods(NUM | CAPS).release(), b""),
            ],
        );
    }

    #[test]
    fn report_event_types() {
        check(
            &kitty(0b10),
            &[
                (K::ch('a'), b"a"),
                (K::ch('a').repeat(), b"a"),
                (K::bare('a').repeat(), b"\x1b[97;1:2u"),
                (K::ch('a').release(), b"\x1b[97;1:3u"),
                (K::ch('a').mods(S).release(), b"\x1b[97;2:3u"),
                // Presses of modified keys keep kitty's legacy encoding.
                (K::ch('a').mods(C), b"\x01"),
                (K::ch('a').mods(A), b"\x1ba"),
                (K::ch('a').mods(C | A), b"\x1b\x01"),
                (K::ch('3').mods(C), b"\x1b"),
                (K::ch('3').mods(S | A), b"\x1b#"),
                (K::ch(' ').mods(C | S), b"\x00"),
                (K::ch(' ').mods(A | S), b"\x1b "),
                // Combinations without a legacy encoding use CSI u.
                (K::ch('i').mods(C | S), b"\x1b[105;6u"),
                (K::ch('3').mods(C | S), b"\x1b[51;6u"),
                (K::ch('a').mods(SUP), b"\x1b[97;9u"),
                (K::ch('a').mods(C).release(), b"\x1b[97;5:3u"),
                (K::ch('a').mods(C).repeat(), b"\x1b[97;5:2u"),
                // Non-Latin layouts fall back to the base layout key.
                (K::bare('с').base('c').mods(C), b"\x03"),
                (K::bare('с').base('c').mods(C | S), b"\x1b[1089;6u"),
                // Escape: ESC for presses and repeats, CSI u for releases.
                (named(NamedKey::Escape), b"\x1b"),
                (named(NamedKey::Escape).repeat(), b"\x1b"),
                (named(NamedKey::Escape).release(), b"\x1b[27;1:3u"),
                (named(NamedKey::Escape).mods(C), b"\x1b[27;5u"),
                // Functional keys use their CSI forms.
                (named(NamedKey::F(1)), b"\x1b[P"),
                (named(NamedKey::ArrowUp).repeat(), b"\x1b[1;1:2A"),
                (named(NamedKey::ArrowUp).release(), b"\x1b[1;1:3A"),
                (named(NamedKey::PageUp).mods(S).release(), b"\x1b[5;2:3~"),
                (named(NamedKey::Enter).mods(C), b"\x1b[13;5u"),
                (named(NamedKey::Enter).mods(C).release(), b"\x1b[13;5:3u"),
                // Keypad keys are the main keys without disambiguate.
                (K::bare('5').numpad().mods(C), b"\x1d"),
                (named(NamedKey::Enter).numpad(), b"\r"),
                (named(NamedKey::Home).numpad().release(), b"\x1b[1;1:3H"),
            ],
        );
        check(
            &kitty(0b11),
            &[
                (named(NamedKey::Backspace), b"\x7f"),
                (named(NamedKey::Backspace).release(), b""),
                (named(NamedKey::Enter).release(), b""),
                (named(NamedKey::Tab).repeat(), b"\t"),
                (named(NamedKey::Escape), b"\x1b[27u"),
                (named(NamedKey::Escape).release(), b"\x1b[27;1:3u"),
                (
                    named(NamedKey::Enter).numpad().release(),
                    b"\x1b[57414;1:3u",
                ),
            ],
        );
    }

    #[test]
    fn report_alternate_keys() {
        check(
            &kitty(0b101),
            &[
                (K::bare('a'), b"a"),
                (K::bare('a').shifted(Some('A')), b"a"),
                (K::bare('a').shifted(Some('A')).mods(S), b"\x1b[97:65;2u"),
                (K::bare('a').base('A'), b"\x1b[97::65u"),
                (
                    K::bare('a').shifted(Some('A')).base('b').mods(S),
                    b"\x1b[97:65:98;2u",
                ),
                (K::ch('a').mods(C | S), b"\x1b[97:65;6u"),
                (K::ch('a').mods(C), b"\x1b[97;5u"),
                // Cyrillic 'с' on the US 'c' key, with Ctrl.
                (K::bare('с').base('c').mods(C), b"\x1b[1089::99;5u"),
                // Text producing keys are still sent as text.
                (K::ch('a').mods(S), b"A"),
                // No alternates for functional keys.
                (named(NamedKey::ArrowUp).mods(S), b"\x1b[1;2A"),
            ],
        );
    }

    #[test]
    fn report_all_keys() {
        check(
            &kitty(0b1000),
            &[
                (K::ch('a'), b"\x1b[97u"),
                (K::ch('a').repeat(), b"\x1b[97u"),
                (K::ch('a').release(), b""),
                (K::ch('a').mods(S), b"\x1b[97;2u"),
                (K::ch('a').mods(C), b"\x1b[97;5u"),
                (K::ch('a').mods(CAPS).text(Some("A")), b"\x1b[97;65u"),
                (K::ch(' '), b"\x1b[32u"),
                (named(NamedKey::ArrowUp), b"\x1b[A"),
                (named(NamedKey::Enter), b"\x1b[13u"),
                (named(NamedKey::Enter).mods(C), b"\x1b[13;5u"),
                (named(NamedKey::Tab), b"\x1b[9u"),
                (named(NamedKey::Backspace), b"\x1b[127u"),
                (named(NamedKey::Escape), b"\x1b[27u"),
                (K::ch('0').numpad(), b"\x1b[57399u"),
                (named(NamedKey::Enter).numpad(), b"\x1b[57414u"),
                // Modifier keys, with their own bit set on press.
                (named(NamedKey::Shift), b"\x1b[57441;2u"),
                (
                    named(NamedKey::Shift).at(KeyLocation::Right),
                    b"\x1b[57447;2u",
                ),
                (named(NamedKey::Control).mods(S), b"\x1b[57442;6u"),
                (
                    named(NamedKey::Alt).at(KeyLocation::Right),
                    b"\x1b[57449;3u",
                ),
                (named(NamedKey::Super), b"\x1b[57444;9u"),
                (named(NamedKey::Hyper), b"\x1b[57445;17u"),
                (
                    named(NamedKey::Meta).at(KeyLocation::Right),
                    b"\x1b[57452;33u",
                ),
                (named(NamedKey::IsoLevel3Shift), b"\x1b[57453u"),
                (named(NamedKey::IsoLevel5Shift), b"\x1b[57454u"),
                (named(NamedKey::CapsLock).mods(CAPS), b"\x1b[57358;65u"),
                (named(NamedKey::NumLock), b"\x1b[57360u"),
                (named(NamedKey::ScrollLock), b"\x1b[57359u"),
            ],
        );
        check(
            &kitty(0b1010),
            &[
                (K::ch('a').release(), b"\x1b[97;1:3u"),
                (named(NamedKey::Enter).release(), b"\x1b[13;1:3u"),
                // On release the caller has already cleared the bit.
                (named(NamedKey::Shift).release(), b"\x1b[57441;1:3u"),
                (named(NamedKey::Shift).mods(S).release(), b"\x1b[57441;2:3u"),
                (named(NamedKey::Control).repeat(), b"\x1b[57442;5:2u"),
            ],
        );
    }

    #[test]
    fn report_associated_text() {
        check(
            &kitty(0b11000),
            &[
                (K::ch('a'), b"\x1b[97;;97u"),
                (K::ch('a').mods(S), b"\x1b[97;2;65u"),
                (K::ch('a').mods(S).text(Some("AB")), b"\x1b[97;2;65:66u"),
                (K::ch('a').mods(C), b"\x1b[97;5u"),
                (K::ch('a').text(Some("\u{1}")), b"\x1b[97u"),
                (K::ch('e').text(Some("é")), b"\x1b[101;;233u"),
                (K::ch('5').numpad(), b"\x1b[57404;;53u"),
                (named(NamedKey::Enter), b"\x1b[13u"),
                (K::ch('a').repeat(), b"\x1b[97;;97u"),
            ],
        );
        check(
            &kitty(0b11010),
            &[
                (K::ch('a').repeat(), b"\x1b[97;1:2;97u"),
                (K::ch('a').release(), b"\x1b[97;1:3u"),
            ],
        );
        check(
            &kitty(0b11111),
            &[
                (K::ch('a').mods(S), b"\x1b[97:65;2;65u"),
                (K::ch('a').mods(S).repeat(), b"\x1b[97:65;2:2;65u"),
                (K::ch('a').mods(S).release(), b"\x1b[97:65;2:3u"),
            ],
        );
        // Associated text needs report all keys.
        check(&kitty(0b10001), &[(K::ch('a'), b"a")]);
    }

    #[test]
    fn long_text_is_cut_at_a_code_point() {
        let long = "世".repeat(100);
        let got = enc(&K::ch('a').text(Some(&long)), &kitty(0b11001));
        assert!(got.len() <= MAX_SEQUENCE, "{}", show(&got));
        assert!(got.starts_with(b"\x1b[97;;19990:19990:"), "{}", show(&got));
        assert!(got.ends_with(b":19990u"), "{}", show(&got));
    }

    #[test]
    fn flags_that_do_not_change_the_encoding_are_legacy() {
        for bits in [0b100, 0b10000, 0b10100] {
            let modes = KeyboardModes {
                app_cursor: true,
                ..kitty(bits)
            };
            check(
                &modes,
                &[
                    (K::ch('a').mods(C), b"\x01"),
                    (K::ch('a').mods(S), b"A"),
                    (named(NamedKey::ArrowUp), b"\x1bOA"),
                    (named(NamedKey::Escape), b"\x1b"),
                    (K::ch('a').release(), b""),
                ],
            );
        }
    }

    #[test]
    fn backspace_honours_decbkm() {
        let modes = KeyboardModes {
            backarrow_sends_bs: true,
            ..kitty(0b1)
        };
        check(&modes, &[(named(NamedKey::Backspace), b"\x08")]);
    }

    #[test]
    fn committed_text() {
        let mut out = Vec::new();
        assert!(encode_text("zażółć", &legacy(), &mut out));
        assert_eq!(out, "zażółć".as_bytes());

        out.clear();
        assert!(encode_text("å", &kitty(0b1000), &mut out));
        assert_eq!(out, "å".as_bytes());

        out.clear();
        assert!(encode_text("å", &kitty(0b11000), &mut out));
        assert_eq!(out, b"\x1b[0;;229u");

        out.clear();
        assert!(encode_text("a\x1b[31m\u{9b}b\n", &legacy(), &mut out));
        assert_eq!(out, b"a[31mb");

        out.clear();
        assert!(!encode_text("\x1b\x07", &kitty(0b11000), &mut out));
        assert!(!encode_text("", &legacy(), &mut out));
        assert!(out.is_empty());
    }

    #[test]
    fn long_committed_text_is_split() {
        let text = "世界".repeat(60);
        let mut out = Vec::new();
        encode_text(&text, &kitty(0b11000), &mut out);
        let mut decoded = String::new();
        let mut count = 0;
        for seq in out.split_inclusive(|&b| b == b'u') {
            count += 1;
            assert!(seq.len() <= MAX_SEQUENCE, "{}", show(seq));
            let body = seq
                .strip_prefix(b"\x1b[0;;")
                .and_then(|s| s.strip_suffix(b"u"))
                .expect("text event");
            for cp in std::str::from_utf8(body).expect("ascii").split(':') {
                let cp: u32 = cp.parse().expect("number");
                decoded.push(char::from_u32(cp).expect("char"));
            }
        }
        assert!(count > 1);
        assert_eq!(decoded, text);
    }

    /// Every key, modifier combination, event type and flag combination:
    /// sequences are well formed and bounded, and with disambiguate no key
    /// event is ambiguous with typed text or legacy control codes.
    #[test]
    fn all_combinations_are_well_formed() {
        let mut keys: Vec<K> = Vec::new();
        for c in "a1`[;/ ".chars() {
            keys.push(K::ch(c));
        }
        keys.push(K::bare('с').base('c'));
        keys.push(K::ch('5').numpad());
        keys.push(K::bare('5').numpad());
        for n in [
            NamedKey::Escape,
            NamedKey::Enter,
            NamedKey::Tab,
            NamedKey::Backspace,
            NamedKey::ArrowUp,
            NamedKey::Home,
            NamedKey::Begin,
            NamedKey::PageUp,
            NamedKey::F(1),
            NamedKey::F(3),
            NamedKey::F(20),
            NamedKey::ContextMenu,
            NamedKey::CapsLock,
            NamedKey::Shift,
            NamedKey::MediaStop,
        ] {
            keys.push(named(n));
            keys.push(named(n).numpad());
        }
        let mut count = 0;
        for bits in 0..32u8 {
            let modes = kitty(bits);
            for key in &keys {
                for mods in 0..=255u8 {
                    let mods = Modifiers::from_bits_truncate(mods);
                    for k in [key.clone().mods(mods), key.clone().mods(mods).repeat()] {
                        for k in [k.clone(), k.release()] {
                            let got = enc(&k, &modes);
                            count += 1;
                            assert!(got.len() <= MAX_SEQUENCE, "{}", show(&got));
                            let disambiguate = bits & 0b1001 != 0;
                            // Without disambiguate, alt+[ legitimately sends `ESC [`.
                            if got.starts_with(b"\x1b[") && disambiguate {
                                let body = &got[2..got.len() - 1];
                                assert!(
                                    body.iter().all(|b| b.is_ascii_digit() || b";:".contains(b)),
                                    "{:?} flags {bits:#b}: {}",
                                    k.0,
                                    show(&got)
                                );
                                assert!(b"u~ABCDEFHPQS".contains(&got[got.len() - 1]));
                            }
                            let typed = mods.bindable() - S == NONE
                                && k.0.text.is_some()
                                && k.0.state != crate::KeyState::Release;
                            if disambiguate && !typed && !got.is_empty() {
                                let legacy_key = got == b"\r" || got == b"\t" || got == b"\x7f";
                                let plain = std::str::from_utf8(&got)
                                    .is_ok_and(|t| !t.chars().any(crate::write::is_control));
                                assert!(
                                    got.starts_with(b"\x1b[") || legacy_key || plain,
                                    "{:?} flags {bits:#b}: {}",
                                    k.0,
                                    show(&got)
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(count > 100_000);
    }
}
