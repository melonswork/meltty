//! The DEC ANSI parser state machine.
//!
//! Follows Paul Williams' state diagram (<https://vt100.net/emu/dec_ansi_parser>)
//! with the changes a modern UTF-8 terminal needs:
//!
//! - Ground state decodes UTF-8; invalid sequences become U+FFFD and
//!   sequences split across [`Parser::advance`] calls are reassembled. Raw
//!   8-bit C1 bytes (`0x80..=0x9F`) are *not* controls: they are invalid
//!   UTF-8 and print as U+FFFD.
//! - Runs of printable text are handed over as one `&str`
//!   ([`Perform::print_str`]) after a vectorizable scan for the next control
//!   byte.
//! - Colon sub-parameters in CSI/DCS parameters (see [`Params`]).
//! - OSC strings end with BEL or ST (`ESC \`); APC strings (kitty graphics)
//!   are collected and dispatched; SOS and PM strings are discarded. Both
//!   have a configurable size cap, beyond which the sequence is dropped.
//! - DCS data is streamed to [`Perform::put`] in slices of the input and
//!   never buffered.
//! - CAN and SUB abort any sequence. An ESC that is not part of ST aborts a
//!   string and starts a new escape sequence.

use crate::params::Params;

/// Maximum number of intermediate bytes (including a private marker such as
/// `?`) kept per sequence. Sequences with more are ignored.
pub const MAX_INTERMEDIATES: usize = 2;

/// Receiver of parsed actions.
///
/// Only [`print`](Perform::print) and [`execute`](Perform::execute) must be
/// implemented; everything else defaults to doing nothing.
pub trait Perform {
    /// Print one character. Never a C0/C1 control or DEL.
    fn print(&mut self, c: char);

    /// Print a run of characters. `s` contains no C0 controls and no DEL.
    /// The default forwards each `char` to [`print`](Perform::print);
    /// override it for speed.
    fn print_str(&mut self, s: &str) {
        for c in s.chars() {
            self.print(c);
        }
    }

    /// Execute a C0 control byte (`0x00..=0x1F` except ESC). CAN and SUB
    /// are also passed here after they aborted a sequence.
    fn execute(&mut self, byte: u8);

    /// An escape sequence `ESC intermediates final` finished.
    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        let _ = (intermediates, byte);
    }

    /// A control sequence `CSI params intermediates final` finished.
    ///
    /// A private marker (`<`, `=`, `>` or `?`) leading the parameters is
    /// passed as the first intermediate byte.
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        let _ = (params, intermediates, action);
    }

    /// An operating system command finished. `payload` is everything between
    /// `ESC ]` and the terminator (the handler splits on `;`).
    /// `bell_terminated` tells whether it ended with BEL rather than ST, so
    /// replies can use the same terminator.
    fn osc_dispatch(&mut self, payload: &[u8], bell_terminated: bool) {
        let _ = (payload, bell_terminated);
    }

    /// A device control string starts: `ESC P params intermediates final`.
    /// Its data follows through [`put`](Perform::put) and it ends with
    /// [`unhook`](Perform::unhook).
    fn hook(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        let _ = (params, intermediates, action);
    }

    /// A chunk of device control string data. Chunk boundaries are
    /// arbitrary (they follow the input buffers).
    fn put(&mut self, data: &[u8]) {
        let _ = data;
    }

    /// The device control string ended. `aborted` is `true` if it was
    /// cancelled (CAN, SUB or an ESC not followed by `\`) rather than
    /// terminated by ST.
    fn unhook(&mut self, aborted: bool) {
        let _ = aborted;
    }

    /// An application program command (`ESC _ payload ESC \`) finished.
    /// Used by the kitty graphics protocol.
    fn apc_dispatch(&mut self, payload: &[u8]) {
        let _ = payload;
    }

    /// Whether [`Parser::advance_until_paused`] stops, checked after
    /// every action of escape sequences and strings (not after text or
    /// control sequences): a performer can set it in a dispatch to finish
    /// slow work before the parser goes on.
    fn paused(&self) -> bool {
        false
    }
}

/// Parser limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParserConfig {
    /// Largest OSC payload in bytes; longer OSC strings are dropped.
    pub max_osc_len: usize,
    /// Largest APC payload in bytes; longer APC strings are dropped.
    pub max_apc_len: usize,
}

impl ParserConfig {
    /// Default OSC cap: 128 MiB, so large OSC 1337 inline images fit.
    pub const DEFAULT_MAX_OSC_LEN: usize = 128 * 1024 * 1024;
    /// Default APC cap: 64 MiB.
    pub const DEFAULT_MAX_APC_LEN: usize = 64 * 1024 * 1024;
}

impl Default for ParserConfig {
    fn default() -> Self {
        ParserConfig {
            max_osc_len: Self::DEFAULT_MAX_OSC_LEN,
            max_apc_len: Self::DEFAULT_MAX_APC_LEN,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    OscString,
    /// SOS, PM and APC strings, and invalid DCS sequences (whose data is
    /// discarded up to ST like an SOS string).
    SosPmApcString,
    /// An ESC arrived inside a string (OSC, APC, SOS/PM, DCS data): a `\`
    /// completes ST, anything else aborts the string.
    StringEscape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StringKind {
    Osc,
    Apc,
    /// SOS or PM: content is discarded.
    Ignored,
    Dcs,
}

/// Capacity above which the string buffer is released after a dispatch, so
/// one huge image does not pin its memory forever.
const RETAINED_STRING_CAPACITY: usize = 64 * 1024;

/// The VT parser. Feed it bytes with [`advance`](Parser::advance).
#[derive(Debug, Clone)]
pub struct Parser {
    state: State,
    params: Params,
    intermediates: [u8; MAX_INTERMEDIATES],
    n_intermediates: usize,
    /// Too many intermediates: the sequence is ignored at dispatch.
    ignoring: bool,
    string_kind: StringKind,
    string: Vec<u8>,
    /// The current OSC/APC exceeded its cap and will be dropped.
    string_overflow: bool,
    /// Bytes of an incomplete UTF-8 sequence carried across calls.
    utf8: [u8; 4],
    utf8_len: usize,
    config: ParserConfig,
}

impl Default for Parser {
    fn default() -> Self {
        Parser::with_config(ParserConfig::default())
    }
}

impl Parser {
    /// A parser with default limits.
    pub fn new() -> Parser {
        Parser::default()
    }

    /// A parser with the given limits.
    pub fn with_config(config: ParserConfig) -> Parser {
        Parser {
            state: State::Ground,
            params: Params::new(),
            intermediates: [0; MAX_INTERMEDIATES],
            n_intermediates: 0,
            ignoring: false,
            string_kind: StringKind::Osc,
            string: Vec::new(),
            string_overflow: false,
            utf8: [0; 4],
            utf8_len: 0,
            config,
        }
    }

    /// Current limits.
    pub fn config(&self) -> ParserConfig {
        self.config
    }

    /// Change the limits. A string being collected is checked against the
    /// new caps from its next byte on.
    pub fn set_config(&mut self, config: ParserConfig) {
        self.config = config;
    }

    /// `true` when the parser is between sequences (ground state, no partial
    /// UTF-8 character pending).
    pub fn is_ground(&self) -> bool {
        self.state == State::Ground && self.utf8_len == 0
    }

    /// Bytes currently allocated for OSC/APC collection (for memory
    /// accounting and tests).
    pub fn string_capacity(&self) -> usize {
        self.string.capacity()
    }

    /// Parse `bytes`, calling `performer` for every action.
    pub fn advance<P: Perform>(&mut self, performer: &mut P, bytes: &[u8]) {
        self.run::<P, false>(performer, bytes);
    }

    /// Parse `bytes` like [`advance`](Parser::advance) until
    /// [`performer.paused()`](Perform::paused) is true after an action of
    /// an escape sequence or string. Returns how many bytes were
    /// consumed: all of them unless it paused; the caller passes the rest
    /// again once the performer is ready.
    pub fn advance_until_paused<P: Perform>(&mut self, performer: &mut P, bytes: &[u8]) -> usize {
        self.run::<P, true>(performer, bytes)
    }

    fn run<P: Perform, const PAUSE: bool>(&mut self, performer: &mut P, bytes: &[u8]) -> usize {
        let mut i = 0;
        while i < bytes.len() {
            let rest = &bytes[i..];
            let state = self.state;
            i += match state {
                State::Ground => self.advance_ground(performer, rest),
                State::OscString | State::SosPmApcString => self.advance_string(performer, rest),
                State::DcsPassthrough => self.advance_dcs(performer, rest),
                State::CsiEntry | State::CsiParam => self.advance_csi_params(performer, rest),
                _ => self.advance_byte(performer, rest[0]),
            };
            if PAUSE
                && !matches!(state, State::Ground | State::CsiEntry | State::CsiParam)
                && performer.paused()
            {
                break;
            }
        }
        i
    }

    // ----- ground: text and C0 controls -------------------------------------

    /// Handle the start of `bytes` in ground state; returns bytes consumed.
    fn advance_ground<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) -> usize {
        if self.utf8_len > 0 {
            return self.advance_utf8_partial(p, bytes[0]);
        }
        let b = bytes[0];
        if is_control(b) {
            match b {
                // `ESC [` (CSI) is by far the most common sequence: skip the
                // escape state.
                0x1B if bytes.get(1) == Some(&b'[') => {
                    self.clear_sequence();
                    self.state = State::CsiEntry;
                    return 2;
                }
                0x1B => self.enter_escape(),
                0x7F => {}
                _ => p.execute(b),
            }
            return 1;
        }
        let end = find_control(bytes);
        self.print_run(p, &bytes[..end], end == bytes.len());
        end
    }

    /// Decode and print a run of non-control bytes. `at_end` tells whether
    /// the run reaches the end of the input (so an incomplete trailing UTF-8
    /// sequence may still be completed by the next call).
    fn print_run<P: Perform>(&mut self, p: &mut P, mut run: &[u8], at_end: bool) {
        loop {
            match std::str::from_utf8(run) {
                Ok(s) => {
                    if !s.is_empty() {
                        p.print_str(s);
                    }
                    return;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0
                        && let Ok(s) = std::str::from_utf8(&run[..valid])
                    {
                        p.print_str(s);
                    }
                    match e.error_len() {
                        Some(n) => {
                            p.print(char::REPLACEMENT_CHARACTER);
                            run = &run[valid + n..];
                        }
                        None => {
                            // Incomplete sequence at the end of the run.
                            let tail = &run[valid..];
                            if at_end {
                                self.utf8[..tail.len()].copy_from_slice(tail);
                                self.utf8_len = tail.len();
                            } else {
                                // A control byte interrupts it.
                                p.print(char::REPLACEMENT_CHARACTER);
                            }
                            return;
                        }
                    }
                }
            }
        }
    }

    /// Continue an incomplete UTF-8 sequence with byte `b`. Returns 1 if `b`
    /// was consumed, 0 if it must be processed again in ground state.
    fn advance_utf8_partial<P: Perform>(&mut self, p: &mut P, b: u8) -> usize {
        let len = self.utf8_len;
        self.utf8[len] = b;
        match std::str::from_utf8(&self.utf8[..=len]) {
            Ok(s) => {
                if let Some(c) = s.chars().next() {
                    p.print(c);
                }
                self.utf8_len = 0;
                1
            }
            Err(e) if e.error_len().is_none() => {
                // Still incomplete (at most 3 bytes are ever pending).
                self.utf8_len = len + 1;
                1
            }
            Err(_) => {
                // The pending bytes form an invalid sequence on their own;
                // `b` starts something new.
                p.print(char::REPLACEMENT_CHARACTER);
                self.utf8_len = 0;
                0
            }
        }
    }

    // ----- strings: OSC, APC, SOS, PM ---------------------------------------

    fn advance_string<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) -> usize {
        let end = find_control(bytes);
        if end > 0 {
            self.push_string(&bytes[..end]);
        }
        if end == bytes.len() {
            return end;
        }
        match bytes[end] {
            0x07 if self.string_kind == StringKind::Osc => {
                self.dispatch_osc(p, true);
                self.state = State::Ground;
            }
            0x1B => self.state = State::StringEscape,
            b @ (0x18 | 0x1A) => {
                self.abort_string();
                self.state = State::Ground;
                p.execute(b);
            }
            // Other C0 controls and DEL are ignored inside strings.
            _ => {}
        }
        end + 1
    }

    fn push_string(&mut self, data: &[u8]) {
        let cap = match self.string_kind {
            StringKind::Osc => self.config.max_osc_len,
            StringKind::Apc => self.config.max_apc_len,
            StringKind::Ignored | StringKind::Dcs => return,
        };
        if self.string_overflow {
            return;
        }
        let len = self.string.len();
        let needed = len.saturating_add(data.len());
        if needed > cap {
            self.string_overflow = true;
            self.release_string();
            return;
        }
        if needed > self.string.capacity() {
            // Grow geometrically, but never past the cap: a 100 MiB image
            // must not reserve 200 MiB.
            let target = needed
                .max(self.string.capacity().saturating_mul(2))
                .min(cap);
            self.string.reserve_exact(target - len);
        }
        self.string.extend_from_slice(data);
    }

    fn dispatch_osc<P: Perform>(&mut self, p: &mut P, bell_terminated: bool) {
        if !self.string_overflow {
            p.osc_dispatch(&self.string, bell_terminated);
        }
        self.release_string();
    }

    fn dispatch_apc<P: Perform>(&mut self, p: &mut P) {
        if !self.string_overflow {
            p.apc_dispatch(&self.string);
        }
        self.release_string();
    }

    fn abort_string(&mut self) {
        self.release_string();
    }

    fn release_string(&mut self) {
        if self.string.capacity() > RETAINED_STRING_CAPACITY {
            self.string = Vec::new();
        } else {
            self.string.clear();
        }
    }

    fn start_string(&mut self, kind: StringKind) {
        self.string_kind = kind;
        self.string.clear();
        self.string_overflow = false;
        self.state = if kind == StringKind::Osc {
            State::OscString
        } else {
            State::SosPmApcString
        };
    }

    // ----- DCS data ---------------------------------------------------------

    fn advance_dcs<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) -> usize {
        let end = find_dcs_end(bytes);
        if end > 0 {
            p.put(&bytes[..end]);
        }
        if end == bytes.len() {
            return end;
        }
        match bytes[end] {
            0x1B => {
                self.string_kind = StringKind::Dcs;
                self.state = State::StringEscape;
            }
            b @ (0x18 | 0x1A) => {
                p.unhook(true);
                self.state = State::Ground;
                p.execute(b);
            }
            // DEL is ignored.
            _ => {}
        }
        end + 1
    }

    // ----- CSI parameters ----------------------------------------------------

    /// Handle bytes in the CSI entry or parameter state: parameter bytes
    /// and the final byte in a tight loop, everything else through
    /// [`advance_byte`](Parser::advance_byte). Returns bytes consumed.
    fn advance_csi_params<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) -> usize {
        for (i, &b) in bytes.iter().enumerate() {
            match b {
                b'0'..=b'9' => self.params.digit(b - b'0'),
                b':' => self.params.colon(),
                b';' => self.params.semicolon(),
                0x40..=0x7E => {
                    self.csi_dispatch(p, b);
                    return i + 1;
                }
                _ => return i + self.advance_byte(p, b),
            }
            self.state = State::CsiParam;
        }
        bytes.len()
    }

    // ----- everything else, byte by byte ------------------------------------

    fn enter_escape(&mut self) {
        self.state = State::Escape;
        self.clear_sequence();
    }

    fn clear_sequence(&mut self) {
        self.params.clear();
        self.n_intermediates = 0;
        self.ignoring = false;
    }

    fn collect(&mut self, b: u8) {
        if self.n_intermediates < MAX_INTERMEDIATES {
            self.intermediates[self.n_intermediates] = b;
            self.n_intermediates += 1;
        } else {
            self.ignoring = true;
        }
    }

    #[inline]
    fn param(&mut self, b: u8) {
        match b {
            b'0'..=b'9' => self.params.digit(b - b'0'),
            b':' => self.params.colon(),
            _ => self.params.semicolon(),
        }
    }

    fn csi_dispatch<P: Perform>(&mut self, p: &mut P, action: u8) {
        self.state = State::Ground;
        if self.ignoring {
            return;
        }
        self.params.finish();
        p.csi_dispatch(
            &self.params,
            &self.intermediates[..self.n_intermediates],
            action,
        );
    }

    fn hook<P: Perform>(&mut self, p: &mut P, action: u8) {
        if self.ignoring {
            self.start_string(StringKind::Ignored);
            return;
        }
        self.params.finish();
        p.hook(
            &self.params,
            &self.intermediates[..self.n_intermediates],
            action,
        );
        self.state = State::DcsPassthrough;
    }

    /// Handle one byte in a state without a bulk fast path. Returns 1 if
    /// consumed, 0 if the byte must be re-processed in the new state.
    fn advance_byte<P: Perform>(&mut self, p: &mut P, b: u8) -> usize {
        if self.state == State::StringEscape {
            return self.advance_string_escape(p, b);
        }

        // "Anywhere" transitions.
        match b {
            0x18 | 0x1A => {
                self.state = State::Ground;
                p.execute(b);
                return 1;
            }
            0x1B => {
                self.enter_escape();
                return 1;
            }
            _ => {}
        }

        match self.state {
            State::Escape => match b {
                0x00..=0x1F => p.execute(b),
                0x20..=0x2F => {
                    self.collect(b);
                    self.state = State::EscapeIntermediate;
                }
                b'[' => {
                    self.clear_sequence();
                    self.state = State::CsiEntry;
                }
                b']' => self.start_string(StringKind::Osc),
                b'P' => {
                    self.clear_sequence();
                    self.state = State::DcsEntry;
                }
                b'X' | b'^' => self.start_string(StringKind::Ignored),
                b'_' => self.start_string(StringKind::Apc),
                0x30..=0x7E => {
                    self.state = State::Ground;
                    p.esc_dispatch(&self.intermediates[..self.n_intermediates], b);
                }
                0x7F => {}
                // Not a valid escape sequence: abandon it and print the text.
                _ => {
                    self.state = State::Ground;
                    return 0;
                }
            },
            State::EscapeIntermediate => match b {
                0x00..=0x1F => p.execute(b),
                0x20..=0x2F => self.collect(b),
                0x30..=0x7E => {
                    self.state = State::Ground;
                    if !self.ignoring {
                        p.esc_dispatch(&self.intermediates[..self.n_intermediates], b);
                    }
                }
                0x7F => {}
                _ => {
                    self.state = State::Ground;
                    return 0;
                }
            },
            State::CsiEntry => match b {
                0x00..=0x1F => p.execute(b),
                0x20..=0x2F => {
                    self.collect(b);
                    self.state = State::CsiIntermediate;
                }
                b'0'..=b';' => {
                    self.param(b);
                    self.state = State::CsiParam;
                }
                b'<'..=b'?' => {
                    self.collect(b);
                    self.state = State::CsiParam;
                }
                0x40..=0x7E => self.csi_dispatch(p, b),
                0x7F => {}
                _ => self.state = State::CsiIgnore,
            },
            State::CsiParam => match b {
                0x00..=0x1F => p.execute(b),
                b'0'..=b';' => self.param(b),
                b'<'..=b'?' => self.state = State::CsiIgnore,
                0x20..=0x2F => {
                    self.collect(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7E => self.csi_dispatch(p, b),
                0x7F => {}
                _ => self.state = State::CsiIgnore,
            },
            State::CsiIntermediate => match b {
                0x00..=0x1F => p.execute(b),
                0x20..=0x2F => self.collect(b),
                0x30..=0x3F => self.state = State::CsiIgnore,
                0x40..=0x7E => self.csi_dispatch(p, b),
                0x7F => {}
                _ => self.state = State::CsiIgnore,
            },
            State::CsiIgnore => match b {
                0x00..=0x1F => p.execute(b),
                0x40..=0x7E => self.state = State::Ground,
                _ => {}
            },
            State::DcsEntry => match b {
                0x00..=0x1F | 0x7F => {}
                0x20..=0x2F => {
                    self.collect(b);
                    self.state = State::DcsIntermediate;
                }
                b'0'..=b';' => {
                    self.param(b);
                    self.state = State::DcsParam;
                }
                b'<'..=b'?' => {
                    self.collect(b);
                    self.state = State::DcsParam;
                }
                0x40..=0x7E => self.hook(p, b),
                _ => self.start_string(StringKind::Ignored),
            },
            State::DcsParam => match b {
                0x00..=0x1F | 0x7F => {}
                b'0'..=b';' => self.param(b),
                b'<'..=b'?' => self.start_string(StringKind::Ignored),
                0x20..=0x2F => {
                    self.collect(b);
                    self.state = State::DcsIntermediate;
                }
                0x40..=0x7E => self.hook(p, b),
                _ => self.start_string(StringKind::Ignored),
            },
            State::DcsIntermediate => match b {
                0x00..=0x1F | 0x7F => {}
                0x20..=0x2F => self.collect(b),
                0x30..=0x3F => self.start_string(StringKind::Ignored),
                0x40..=0x7E => self.hook(p, b),
                _ => self.start_string(StringKind::Ignored),
            },
            // These have bulk handlers; `advance` never routes them here.
            State::Ground
            | State::OscString
            | State::SosPmApcString
            | State::DcsPassthrough
            | State::StringEscape => return 0,
        }
        1
    }

    /// The byte after an ESC inside a string.
    fn advance_string_escape<P: Perform>(&mut self, p: &mut P, b: u8) -> usize {
        if b == b'\\' {
            match self.string_kind {
                StringKind::Osc => self.dispatch_osc(p, false),
                StringKind::Apc => self.dispatch_apc(p),
                StringKind::Ignored => self.release_string(),
                StringKind::Dcs => p.unhook(false),
            }
            self.state = State::Ground;
            return 1;
        }
        // Not ST: the string is aborted and the ESC starts a new sequence.
        match self.string_kind {
            StringKind::Dcs => p.unhook(true),
            _ => self.abort_string(),
        }
        self.enter_escape();
        0
    }
}

/// C0 control or DEL.
#[inline(always)]
fn is_control(b: u8) -> bool {
    b < 0x20 || b == 0x7F
}

/// Index of the first byte matching `pred`, or `bytes.len()`.
///
/// Checks 16 bytes per step with a branch-free reduction that LLVM turns
/// into SIMD compares, then finds the exact position in the hit chunk.
#[inline(always)]
fn find_byte(bytes: &[u8], pred: impl Fn(u8) -> bool) -> usize {
    const CHUNK: usize = 16;
    let (chunks, _) = bytes.as_chunks::<CHUNK>();
    let mut offset = 0;
    for chunk in chunks {
        if chunk.iter().fold(false, |hit, &b| hit | pred(b)) {
            break;
        }
        offset += CHUNK;
    }
    offset
        + bytes[offset..]
            .iter()
            .position(|&b| pred(b))
            .unwrap_or(bytes.len() - offset)
}

/// Index of the first C0 control or DEL in `bytes`, or `bytes.len()`.
#[inline]
fn find_control(bytes: &[u8]) -> usize {
    find_byte(bytes, is_control)
}

/// Bytes that end or interrupt DCS data: CAN, SUB, ESC and DEL.
#[inline(always)]
fn is_dcs_special(b: u8) -> bool {
    b == 0x18 || b == 0x1A || b == 0x1B || b == 0x7F
}

/// Index of the first byte that interrupts DCS data, or `bytes.len()`.
#[inline]
fn find_dcs_end(bytes: &[u8]) -> usize {
    find_byte(bytes, is_dcs_special)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_control_positions() {
        assert_eq!(find_control(b""), 0);
        assert_eq!(find_control(b"abc"), 3);
        assert_eq!(find_control(b"\x1b"), 0);
        for pos in 0..40 {
            let mut v = vec![b'x'; 40];
            v[pos] = b'\n';
            assert_eq!(find_control(&v), pos);
            v[pos] = 0x7F;
            assert_eq!(find_control(&v), pos);
            v[pos] = 0x80;
            assert_eq!(find_control(&v), 40);
        }
    }

    #[test]
    fn find_dcs_end_positions() {
        for pos in 0..40 {
            let mut v = vec![b'#'; 40];
            v[pos] = b'\n';
            assert_eq!(find_dcs_end(&v), 40);
            v[pos] = 0x1B;
            assert_eq!(find_dcs_end(&v), pos);
            v[pos] = 0x18;
            assert_eq!(find_dcs_end(&v), pos);
        }
    }
}
