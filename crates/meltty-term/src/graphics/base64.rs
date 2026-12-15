//! Base64 decoding of graphics command payloads.
//!
//! Standard alphabet; the `=` padding is optional (chunked transmissions
//! split the encoded data at arbitrary multiples of four characters, and
//! some clients drop the padding of the last chunk). Anything else is an
//! error.

/// Decoding value of each byte; `INVALID` for bytes outside the alphabet.
const INVALID: u8 = 0xff;

const TABLE: [u8; 256] = {
    let mut table = [INVALID; 256];
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut i = 0;
    while i < alphabet.len() {
        table[alphabet[i] as usize] = i as u8;
        i += 1;
    }
    table
};

/// Decode `input` into `out` (cleared first). Returns `false` for invalid
/// input (bad characters, padding in the middle, a dangling single
/// character).
pub(crate) fn decode(input: &[u8], out: &mut Vec<u8>) -> bool {
    out.clear();
    let data = trim_padding(input);
    out.reserve(data.len() / 4 * 3 + 3);
    let (chunks, rest) = data.as_chunks::<4>();
    for chunk in chunks {
        let mut n = 0u32;
        for &b in chunk {
            let v = TABLE[usize::from(b)];
            if v == INVALID {
                return false;
            }
            n = n << 6 | u32::from(v);
        }
        out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
    }
    if rest.len() == 1 {
        return false;
    }
    if !rest.is_empty() {
        let mut n = 0u32;
        for &b in rest {
            let v = TABLE[usize::from(b)];
            if v == INVALID {
                return false;
            }
            n = n << 6 | u32::from(v);
        }
        n <<= 6 * (4 - rest.len());
        out.push((n >> 16) as u8);
        if rest.len() == 3 {
            out.push((n >> 8) as u8);
        }
    }
    true
}

/// Base64 decoding of data that arrives in parts (iTerm2's multipart
/// files): characters are taken four at a time across parts, whitespace
/// is skipped, and padding ends a group early, so parts that were encoded
/// separately decode too.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Stream {
    /// Bits of the group being read.
    bits: u32,
    /// Characters in the group.
    len: u8,
}

impl Stream {
    /// Decode `input`, appending to `out`. `false` on a character
    /// outside the alphabet.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) -> bool {
        for &b in input {
            let v = TABLE[usize::from(b)];
            if v == INVALID {
                match b {
                    b'=' => self.flush(out),
                    b if b.is_ascii_whitespace() => {}
                    _ => return false,
                }
                continue;
            }
            self.bits = self.bits << 6 | u32::from(v);
            self.len += 1;
            if self.len == 4 {
                let n = self.bits;
                out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
                self.bits = 0;
                self.len = 0;
            }
        }
        true
    }

    /// The data ended: decode an unpadded last group. `false` if a single
    /// character dangles.
    pub fn finish(&mut self, out: &mut Vec<u8>) -> bool {
        let ok = self.len != 1;
        self.flush(out);
        ok
    }

    /// Decode a partial group (2 or 3 characters).
    fn flush(&mut self, out: &mut Vec<u8>) {
        let n = self.bits << (6 * (4 - u32::from(self.len)));
        match self.len {
            2 => out.push((n >> 16) as u8),
            3 => out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8]),
            _ => {}
        }
        self.bits = 0;
        self.len = 0;
    }
}

/// `input` without its trailing padding (at most two `=`, and only where
/// padding can be).
fn trim_padding(input: &[u8]) -> &[u8] {
    let mut end = input.len();
    let mut pads = 0;
    while end > 0 && input[end - 1] == b'=' && pads < 2 {
        end -= 1;
        pads += 1;
    }
    &input[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        decode(s.as_bytes(), &mut out).then_some(out)
    }

    #[test]
    fn decodes_padded_and_unpadded() {
        assert_eq!(dec("").unwrap(), b"");
        assert_eq!(dec("YQ==").unwrap(), b"a");
        assert_eq!(dec("YQ").unwrap(), b"a");
        assert_eq!(dec("YWI=").unwrap(), b"ab");
        assert_eq!(dec("YWI").unwrap(), b"ab");
        assert_eq!(dec("YWJj").unwrap(), b"abc");
        assert_eq!(dec("/+/+").unwrap(), [0xff, 0xef, 0xfe]);
    }

    fn stream(parts: &[&str]) -> Option<Vec<u8>> {
        let mut s = Stream::default();
        let mut out = Vec::new();
        for part in parts {
            if !s.feed(part.as_bytes(), &mut out) {
                return None;
            }
        }
        s.finish(&mut out).then_some(out)
    }

    #[test]
    fn stream_decodes_across_parts() {
        assert_eq!(stream(&["aGVsbG8gd29y", "bGQ="]).unwrap(), b"hello world");
        assert_eq!(
            stream(&["aGVs", "bG8g", "d29y", "bGQ"]).unwrap(),
            b"hello world"
        );
        assert_eq!(
            stream(&["a", "GVsbG", "8gd29ybG", "Q="]).unwrap(),
            b"hello world"
        );
        // Parts encoded separately, each padded.
        assert_eq!(stream(&["YQ==", "YWI=", "YWJj"]).unwrap(), b"aababc");
        // Whitespace is skipped.
        assert_eq!(stream(&["aGVs\r\nbG8=\n"]).unwrap(), b"hello");
        assert_eq!(stream(&[""]).unwrap(), b"");
    }

    #[test]
    fn stream_rejects_garbage() {
        assert!(stream(&["aGVs", "b"]).is_none(), "dangling character");
        assert!(stream(&["aG-s"]).is_none());
        assert!(stream(&["aGVs\x1b"]).is_none());
    }

    #[test]
    fn rejects_garbage() {
        assert!(dec("Y").is_none());
        assert!(dec("YQ==YQ==").is_none());
        assert!(dec("Y Q=").is_none());
        assert!(dec("YQ-_").is_none());
        assert!(dec("YQ===").is_none());
        assert!(dec("\u{1b}abc").is_none());
    }
}
