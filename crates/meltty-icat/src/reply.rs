//! Reading the terminal's answers to the support queries.
//!
//! The answers arrive on the terminal's input mixed with whatever the
//! user typed, so this is a small escape sequence scanner that picks out
//! the few answers it knows and drops everything else. Its memory is
//! bounded: an over-long sequence is skipped, not stored.

/// Longest escape sequence kept for parsing.
const MAX_SEQUENCE: usize = 4096;

/// What the terminal answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answers {
    /// Graphics answers: image id and whether the message was `OK`.
    pub graphics: Vec<(u32, bool)>,
    /// The primary device attributes (`CSI ? … c`), once they arrived.
    pub attributes: Option<Vec<u32>>,
    /// Cell size in pixels (`CSI 6 ; height ; width t`).
    pub cell_size: Option<(u32, u32)>,
    /// Text area size in pixels (`CSI 4 ; height ; width t`).
    pub window_pixels: Option<(u32, u32)>,
    /// The terminal's name and version (XTVERSION, `DCS > | text ST`).
    pub version: Option<String>,
    /// Ctrl-C was typed while waiting.
    pub interrupted: bool,
}

impl Answers {
    /// Whether the graphics query with this id was answered `OK`.
    pub fn ok(&self, id: u32) -> bool {
        self.graphics.iter().any(|&(i, ok)| i == id && ok)
    }

    /// Whether the device attributes, asked for last, arrived: every
    /// earlier answer has arrived too (terminals answer in order).
    pub fn complete(&self) -> bool {
        self.attributes.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Csi,
    /// A string (APC, DCS, OSC, PM, SOS) up to ST or BEL.
    Str,
    /// ESC inside a string: `\` ends it.
    StrEscape,
}

/// The scanner.
#[derive(Debug, Clone)]
pub struct Scanner {
    state: State,
    /// The sequence's introducer (`[`, `_`, `P`, `]` …).
    kind: u8,
    buf: Vec<u8>,
    /// The sequence outgrew [`MAX_SEQUENCE`]: skip to its end.
    overflow: bool,
    /// What was found so far.
    pub answers: Answers,
}

impl Default for Scanner {
    fn default() -> Self {
        Scanner::new()
    }
}

impl Scanner {
    /// A scanner that has seen nothing.
    pub fn new() -> Scanner {
        Scanner {
            state: State::Ground,
            kind: 0,
            buf: Vec::new(),
            overflow: false,
            answers: Answers::default(),
        }
    }

    /// Scan `bytes`. Returns `true` once there is no need to read on: the
    /// device attributes arrived (they are asked for last) or Ctrl-C was
    /// typed. The rest of `bytes` is not scanned then.
    pub fn feed(&mut self, bytes: &[u8]) -> bool {
        for &b in bytes {
            self.byte(b);
            if self.answers.complete() || self.answers.interrupted {
                return true;
            }
        }
        false
    }

    fn byte(&mut self, b: u8) {
        match self.state {
            State::Ground => match b {
                0x1b => self.state = State::Escape,
                0x03 => self.answers.interrupted = true,
                _ => {}
            },
            State::Escape => match b {
                b'[' => self.start(State::Csi, b),
                b'_' | b'P' | b']' | b'^' | b'X' => self.start(State::Str, b),
                0x1b => {}
                _ => self.state = State::Ground,
            },
            State::Csi => match b {
                0x40..=0x7e => {
                    self.push(b);
                    self.csi();
                    self.state = State::Ground;
                }
                0x20..=0x3f => self.push(b),
                0x1b => self.state = State::Escape,
                // Anything else cancels the sequence.
                _ => self.state = State::Ground,
            },
            State::Str => match b {
                0x1b => self.state = State::StrEscape,
                0x07 => {
                    self.string();
                    self.state = State::Ground;
                }
                _ => self.push(b),
            },
            State::StrEscape => {
                if b == b'\\' {
                    self.string();
                    self.state = State::Ground;
                } else {
                    // An unterminated string: the ESC starts something new.
                    self.state = State::Escape;
                    self.byte(b);
                }
            }
        }
    }

    fn start(&mut self, state: State, kind: u8) {
        self.state = state;
        self.kind = kind;
        self.buf.clear();
        self.overflow = false;
    }

    fn push(&mut self, b: u8) {
        if self.buf.len() < MAX_SEQUENCE {
            self.buf.push(b);
        } else {
            self.overflow = true;
        }
    }

    /// A complete CSI sequence is in `buf` (final byte last).
    fn csi(&mut self) {
        if self.overflow {
            return;
        }
        let Some((&last, body)) = self.buf.split_last() else {
            return;
        };
        match (body.first(), last) {
            (Some(b'?'), b'c') => {
                let attributes = numbers(&body[1..]);
                self.answers.attributes = Some(attributes);
            }
            (_, b't') => match numbers(body)[..] {
                [6, height, width] if height > 0 && width > 0 => {
                    self.answers.cell_size = Some((width, height));
                }
                [4, height, width] if height > 0 && width > 0 => {
                    self.answers.window_pixels = Some((width, height));
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// A complete string is in `buf`.
    fn string(&mut self) {
        if self.overflow {
            return;
        }
        match self.kind {
            b'_' => {
                if let Some(body) = self.buf.strip_prefix(b"G")
                    && let Some(answer) = graphics_answer(body)
                {
                    // Bounded: a flood of answers keeps only the first.
                    if self.answers.graphics.len() < 64 {
                        self.answers.graphics.push(answer);
                    }
                }
            }
            b'P' => {
                if let Some(text) = self.buf.strip_prefix(b">|") {
                    let text: String = String::from_utf8_lossy(text)
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(128)
                        .collect();
                    self.answers.version = Some(text);
                }
            }
            _ => {}
        }
    }
}

/// `keys;message` of a graphics answer: the image id and whether the
/// message is `OK`.
fn graphics_answer(body: &[u8]) -> Option<(u32, bool)> {
    let (keys, message) = match body.iter().position(|&b| b == b';') {
        Some(i) => (&body[..i], &body[i + 1..]),
        None => (body, &[][..]),
    };
    let id = keys.split(|&b| b == b',').find_map(|kv| {
        let value = kv.strip_prefix(b"i=")?;
        std::str::from_utf8(value).ok()?.parse::<u32>().ok()
    })?;
    Some((id, message == b"OK"))
}

/// The numbers of a parameter string (`1;2;3`), missing ones as 0, at
/// most 32 of them.
fn numbers(params: &[u8]) -> Vec<u32> {
    params
        .split(|&b| b == b';')
        .take(32)
        .map(|p| {
            p.iter()
                .take_while(|b| b.is_ascii_digit())
                .fold(0u32, |n, &d| {
                    n.saturating_mul(10).saturating_add(u32::from(d - b'0'))
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(input: &[u8]) -> (bool, Answers) {
        let mut s = Scanner::new();
        let done = s.feed(input);
        (done, s.answers)
    }

    #[test]
    fn kitty_answers_then_device_attributes() {
        let input = b"\x1b_Gi=1;OK\x1b\\\x1b_Gi=2;EBADF:Failed to read image file\x1b\\\
                      \x1b_Gi=3;OK\x1b\\\x1b[6;20;10t\x1b[?62;4;22c";
        let (done, a) = scan(input);
        assert!(done);
        assert!(a.ok(1) && !a.ok(2) && a.ok(3) && !a.ok(4));
        assert_eq!(a.cell_size, Some((10, 20)));
        assert_eq!(a.attributes, Some(vec![62, 4, 22]));
    }

    #[test]
    fn stops_at_the_device_attributes() {
        let mut s = Scanner::new();
        assert!(!s.feed(b"\x1b_Gi=1;OK\x1b\\"));
        assert!(s.feed(b"\x1b[?1;2cmore typed text"));
        assert!(s.answers.ok(1));
    }

    #[test]
    fn split_anywhere() {
        let input = b"x\x1b_Gi=7;OK\x1b\\\x1bP>|meltty 0.1.0\x1b\\\x1b[4;600;800t\x1b[?62c";
        for split in 0..input.len() {
            let mut s = Scanner::new();
            let done = s.feed(&input[..split]) || s.feed(&input[split..]);
            assert!(done, "split at {split}");
            assert!(s.answers.ok(7), "split at {split}");
            assert_eq!(s.answers.version.as_deref(), Some("meltty 0.1.0"));
            assert_eq!(s.answers.window_pixels, Some((800, 600)));
        }
    }

    #[test]
    fn typed_keys_are_skipped() {
        let (done, a) = scan(b"ls -l\r\x1b[A\x1bOP\x1b_Gi=1;OK\x1b\\");
        assert!(!done);
        assert!(a.ok(1));
    }

    #[test]
    fn ctrl_c_interrupts() {
        let (done, a) = scan(b"\x1b_Gi=1;OK\x1b\\\x03");
        assert!(done && a.interrupted);
    }

    #[test]
    fn garbage_never_panics_and_stays_bounded() {
        let mut s = Scanner::new();
        let mut seed = 0x1234_5678_u32;
        for _ in 0..200_000 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            // Escape-heavy noise, without Ctrl-C and DA1 finals.
            let b = match seed % 7 {
                0 => 0x1b,
                1 => b'_',
                2 => b'[',
                3 => b'G',
                _ => (seed >> 8) as u8,
            };
            if b == 0x03 || b == b'c' {
                continue;
            }
            s.feed(&[b]);
            assert!(s.buf.len() <= MAX_SEQUENCE);
            assert!(s.answers.graphics.len() <= 64);
        }
        // An endless string is dropped, and what follows still parses.
        let mut s = Scanner::new();
        s.feed(b"\x1b_G");
        s.feed(&vec![b'i'; 100_000]);
        assert!(s.feed(b"\x1b\\\x1b[?62c"));
        assert!(s.answers.graphics.is_empty());
    }

    #[test]
    fn odd_answers_are_ignored() {
        let (_, a) = scan(b"\x1b_Gi=x;OK\x1b\\\x1b_Gp=1;OK\x1b\\\x1b[6;0;0t\x1b[8;24;80t");
        assert!(a.graphics.is_empty());
        assert_eq!(a.cell_size, None);
        let (_, a) = scan(b"\x1b_Gi=99999999999;OK\x1b\\");
        assert!(a.graphics.is_empty(), "id out of range");
        assert_eq!(numbers(b"99999999999;;3"), [u32::MAX, 0, 3]);
    }
}
