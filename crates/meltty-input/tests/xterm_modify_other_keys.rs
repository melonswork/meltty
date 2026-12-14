//! Legacy and modifyOtherKeys encoding checked against xterm's published
//! us-pc105 table (`tests/data/xterm-modify-other-keys-us.tsv`).

use meltty_input::{Key, KeyEvent, KeyboardModes, Modifiers, NamedKey, encode_key};

const TABLE: &str = include_str!("data/xterm-modify-other-keys-us.tsv");

/// The US layout: unshifted and shifted characters.
const US: &str = "`1234567890-=[]\\;',./abcdefghijklmnopqrstuvwxyz ";
const US_SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?ABCDEFGHIJKLMNOPQRSTUVWXYZ ";

fn shifted(c: char) -> Option<char> {
    let i = US.chars().position(|u| u == c)?;
    US_SHIFTED.chars().nth(i)
}

/// Decode the table's notation into bytes.
fn decode(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('E') => out.push(0x1b),
                Some('s') => out.push(b' '),
                Some('r') => out.push(b'\r'),
                Some('t') => out.push(b'\t'),
                Some('b') => out.push(0x08),
                Some('n') => out.push(b'\n'),
                Some('f') => out.push(0x0c),
                Some(c) => out.extend_from_slice(c.to_string().as_bytes()),
                None => panic!("dangling backslash in {s:?}"),
            },
            '^' => match chars.next() {
                Some('?') => out.push(0x7f),
                Some(c) => out.push(c as u8 & 0x1f),
                None => panic!("dangling caret in {s:?}"),
            },
            c => out.extend_from_slice(c.to_string().as_bytes()),
        }
    }
    out
}

fn event(key: &str, mods: &str) -> KeyEvent {
    let mut m = Modifiers::empty();
    m.set(Modifiers::SHIFT, mods.contains('s'));
    m.set(Modifiers::ALT, mods.contains('a'));
    m.set(Modifiers::CTRL, mods.contains('c'));
    let key = match key {
        "Return" => Key::Named(NamedKey::Enter),
        "Escape" => Key::Named(NamedKey::Escape),
        "Tab" => Key::Named(NamedKey::Tab),
        "\\s" => Key::Char(' '),
        "\\\\" => Key::Char('\\'),
        k => Key::Char(k.chars().next().expect("key")),
    };
    let (shifted, text) = match key {
        Key::Char(c) => {
            let s = shifted(c).filter(|&s| s != c);
            let typed = if m.contains(Modifiers::SHIFT) {
                s.unwrap_or(c)
            } else {
                c
            };
            // What X reports: Ctrl turns the text into a control character.
            let text = (!m.contains(Modifiers::CTRL)).then(|| typed.to_string());
            (s, text)
        }
        Key::Named(_) => (None, None),
    };
    KeyEvent {
        key,
        shifted,
        text,
        mods: m,
        ..KeyEvent::default()
    }
}

#[test]
fn matches_xterm_us_table() {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in TABLE.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), 5, "bad line {line:?}");
        let ev = event(fields[0], fields[1]);
        for level in 0..=2u8 {
            let modes = KeyboardModes {
                modify_other_keys: level,
                // The table was generated with Alt not sending ESC.
                alt_sends_escape: false,
                ..KeyboardModes::default()
            };
            let want = decode(fields[2 + usize::from(level)]);
            let mut got = Vec::new();
            encode_key(&ev, &modes, &mut got);
            count += 1;
            if got != want {
                failures.push(format!(
                    "{} {} mode {level}: want {} got {}",
                    fields[0],
                    fields[1],
                    want.escape_ascii(),
                    got.escape_ascii()
                ));
            }
        }
    }
    assert!(count > 1000, "table not loaded");
    assert!(
        failures.is_empty(),
        "{} of {count} cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
