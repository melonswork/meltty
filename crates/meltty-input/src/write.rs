//! Allocation-free helpers for appending escape sequences to a byte buffer.

/// ESC (0x1b).
pub(crate) const ESC: u8 = 0x1b;

/// Append `ESC [`.
pub(crate) fn csi(out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b[");
}

/// Append `ESC O`.
pub(crate) fn ss3(out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1bO");
}

/// Append `n` in decimal.
pub(crate) fn decimal(out: &mut Vec<u8>, mut n: u32) {
    let mut buf = [0u8; 10];
    let mut i = buf.len();
    loop {
        i -= 1;
        // `n % 10` is always < 10, so the cast cannot truncate.
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[i..]);
}

/// Number of decimal digits in `n`.
pub(crate) fn decimal_len(mut n: u32) -> usize {
    let mut len = 1;
    while n >= 10 {
        n /= 10;
        len += 1;
    }
    len
}

/// Append `c` as UTF-8.
pub(crate) fn utf8(out: &mut Vec<u8>, c: char) {
    let mut buf = [0u8; 4];
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}

/// Whether `c` is a C0 control, DEL or a C1 control.
pub(crate) fn is_control(c: char) -> bool {
    matches!(c, '\0'..='\x1f' | '\x7f'..='\u{9f}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_writes_all_digits() {
        for n in [0, 1, 9, 10, 99, 100, 57441, 1_000_000, u32::MAX] {
            let mut out = Vec::new();
            decimal(&mut out, n);
            assert_eq!(out, n.to_string().into_bytes());
            assert_eq!(decimal_len(n), out.len());
        }
    }

    #[test]
    fn control_characters() {
        for c in [
            '\0', '\t', '\r', '\x1b', '\x1f', '\x7f', '\u{80}', '\u{9b}', '\u{9f}',
        ] {
            assert!(is_control(c), "{c:?}");
        }
        for c in [' ', 'a', '~', '\u{a0}', 'ą', '世'] {
            assert!(!is_control(c), "{c:?}");
        }
    }
}
