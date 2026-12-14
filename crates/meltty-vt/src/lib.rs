//! VT/ANSI escape sequence parser for meltty.
//!
//! A DEC ANSI parser state machine
//! (<https://vt100.net/emu/dec_ansi_parser>) adapted for a modern UTF-8
//! terminal: it turns a byte stream into actions delivered to a
//! [`Perform`] implementation.
//!
//! - Text in ground state is UTF-8 decoded (invalid sequences become
//!   U+FFFD) and runs of it are delivered as one `&str`
//!   ([`Perform::print_str`]).
//! - C0 controls go to [`Perform::execute`]; raw 8-bit C1 bytes are *not*
//!   controls.
//! - `ESC` sequences, CSI sequences with colon sub-parameters
//!   ([`Params`]), OSC strings (BEL or ST terminated), DCS strings
//!   (streamed through [`Perform::hook`] / [`Perform::put`] /
//!   [`Perform::unhook`]), and APC strings (kitty graphics).
//! - OSC and APC payloads are capped ([`ParserConfig`]); a sequence over
//!   its cap is dropped without further allocation.
//!
//! ```
//! use meltty_vt::{Params, Parser, Perform};
//!
//! #[derive(Default)]
//! struct Log(Vec<String>);
//!
//! impl Perform for Log {
//!     fn print(&mut self, c: char) {
//!         self.0.push(c.to_string());
//!     }
//!     fn print_str(&mut self, s: &str) {
//!         self.0.push(s.to_owned());
//!     }
//!     fn execute(&mut self, byte: u8) {
//!         self.0.push(format!("exec {byte:#04x}"));
//!     }
//!     fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], action: u8) {
//!         self.0.push(format!("csi {params:?} {intermediates:?} {}", action as char));
//!     }
//! }
//!
//! let mut parser = Parser::new();
//! let mut log = Log::default();
//! parser.advance(&mut log, b"hi\x1b[38:2::255:0:0mok\n");
//! assert_eq!(
//!     log.0,
//!     ["hi", "csi [38:2::255:0:0] [] m", "ok", "exec 0x0a"]
//! );
//! ```
//!
//! See `docs/ARCHITECTURE.md` for this crate's place in meltty.

mod params;
mod parser;

pub use params::{MAX_PARAMS, MAX_VALUES, Param, Params, ParamsIter};
pub use parser::{MAX_INTERMEDIATES, Parser, ParserConfig, Perform};
