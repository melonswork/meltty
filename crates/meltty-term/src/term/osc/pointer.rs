//! Pointer shapes (OSC 22): `OSC 22 ; [op] names ST`.
//!
//! - no prefix or `=`: set the current shape (an empty name resets to
//!   the default),
//! - `>a,b`: push shapes, the last becomes current,
//! - `<`: pop one,
//! - `?a,b`: ask which shapes are supported (`1,0`), or for
//!   `__current__`, `__default__` and `__grabbed__`; the first
//!   [`MAX_POINTER_QUERY`] names are answered.
//!
//! The primary and alternate screens have their own stacks, at most
//! [`MAX_POINTER_STACK`] deep (pushing more drops the oldest). Unknown
//! shape names are ignored.

use crate::event::{TermEvent, Terminator};
use crate::pointer::PointerShape;
use crate::term::Terminal;

/// Depth of each pointer shape stack.
pub(crate) const MAX_POINTER_STACK: usize = 16;

/// Most names answered per query (more than there are names to ask
/// about), so the reply stays small whatever the payload.
const MAX_POINTER_QUERY: usize = 64;

impl Terminal {
    /// OSC 22.
    pub(super) fn osc_pointer_shape(&mut self, rest: &[u8], terminator: Terminator) {
        let Ok(text) = std::str::from_utf8(rest) else {
            return;
        };
        let before = self.pointer_shape();
        match text.as_bytes().first() {
            Some(b'?') => {
                let mut reply = String::from("\x1b]22;");
                let names = text[1..].split(',').take(MAX_POINTER_QUERY);
                for (i, name) in names.enumerate() {
                    if i > 0 {
                        reply.push(',');
                    }
                    reply.push_str(match name {
                        "__current__" => before.map_or("0", PointerShape::name),
                        "__default__" => PointerShape::Text.name(),
                        "__grabbed__" => PointerShape::Default.name(),
                        name if PointerShape::from_name(name).is_some() => "1",
                        _ => "0",
                    });
                }
                reply.push_str(terminator.as_str());
                self.reply(reply);
                return;
            }
            Some(b'>') => {
                for shape in text[1..].split(',').filter_map(PointerShape::from_name) {
                    let stack = self.pointer_stack();
                    if stack.len() >= MAX_POINTER_STACK {
                        stack.remove(0);
                    }
                    stack.push(shape);
                }
            }
            Some(b'<') => {
                self.pointer_stack().pop();
            }
            _ => {
                let name = text.strip_prefix('=').unwrap_or(text);
                if name.is_empty() {
                    self.pointer_stack().clear();
                } else if let Some(shape) = PointerShape::from_name(name) {
                    let stack = self.pointer_stack();
                    match stack.last_mut() {
                        Some(top) => *top = shape,
                        None => stack.push(shape),
                    }
                }
            }
        }
        self.pointer_shape_maybe_changed(before);
    }

    /// The active screen's pointer shape stack.
    fn pointer_stack(&mut self) -> &mut Vec<PointerShape> {
        if self.alt_active {
            &mut self.pointer_alt
        } else {
            &mut self.pointer_primary
        }
    }

    /// The pointer shape the application wants over the terminal, if
    /// any (`None`: the terminal's choice, usually a text beam).
    pub fn pointer_shape(&self) -> Option<PointerShape> {
        let stack = if self.alt_active {
            &self.pointer_alt
        } else {
            &self.pointer_primary
        };
        stack.last().copied()
    }

    /// Queue a [`TermEvent::PointerShapeChanged`] if the shape is no
    /// longer `before`.
    pub(crate) fn pointer_shape_maybe_changed(&mut self, before: Option<PointerShape>) {
        let now = self.pointer_shape();
        if now != before {
            self.push_event(TermEvent::PointerShapeChanged(now));
        }
    }
}
