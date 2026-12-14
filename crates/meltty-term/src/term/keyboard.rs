//! Keyboard protocol negotiation: the kitty keyboard protocol flag stack
//! (<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>) and xterm's
//! modifyOtherKeys (XTMODKEYS).

use meltty_input::KittyKeyboardFlags;
use meltty_vt::Params;

use super::Terminal;

/// Entries kept per stack; pushing onto a full stack drops the oldest
/// entry (like kitty).
const STACK_DEPTH: usize = 8;

/// A stack of kitty keyboard flags. Each screen has its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct KittyFlagStack {
    entries: [KittyKeyboardFlags; STACK_DEPTH],
    len: usize,
}

impl KittyFlagStack {
    /// The active flags: the top entry, or none on an empty stack.
    pub fn current(&self) -> KittyKeyboardFlags {
        match self.len {
            0 => KittyKeyboardFlags::empty(),
            n => self.entries[n - 1],
        }
    }

    /// `CSI > flags u`.
    pub fn push(&mut self, flags: KittyKeyboardFlags) {
        if self.len == STACK_DEPTH {
            self.entries.copy_within(1.., 0);
            self.len -= 1;
        }
        self.entries[self.len] = flags;
        self.len += 1;
    }

    /// `CSI < n u`: popping more entries than the stack holds empties it.
    pub fn pop(&mut self, n: usize) {
        self.len = self.len.saturating_sub(n);
    }

    /// `CSI = flags ; mode u`: replace (1), set (2) or clear (3) bits of
    /// the top entry. On an empty stack this creates the first entry, like
    /// kitty.
    pub fn modify(&mut self, flags: KittyKeyboardFlags, mode: u16) {
        let current = self.current();
        let new = match mode {
            1 => flags,
            2 => current | flags,
            3 => current - flags,
            _ => return,
        };
        if self.len == 0 {
            self.len = 1;
        }
        self.entries[self.len - 1] = new;
    }
}

/// Flags from a parameter; unknown bits are ignored.
fn flags(value: u16) -> KittyKeyboardFlags {
    KittyKeyboardFlags::from_bits_truncate((value & 0xFF) as u8)
}

impl Terminal {
    /// The kitty flag stack of the active screen.
    fn kitty_stack(&mut self) -> &mut KittyFlagStack {
        if self.alt_active {
            &mut self.kitty_alt
        } else {
            &mut self.kitty_primary
        }
    }

    /// Make the key encoder flags follow the active screen's stack.
    pub(crate) fn sync_kitty_flags(&mut self) {
        self.keyboard.kitty = self.kitty_stack().current();
    }

    /// `CSI > flags u`: push.
    pub(crate) fn kitty_keyboard_push(&mut self, params: &Params) {
        let f = flags(params.value_or(0, 0));
        self.kitty_stack().push(f);
        self.sync_kitty_flags();
    }

    /// `CSI < n u`: pop `n` entries (default 1).
    pub(crate) fn kitty_keyboard_pop(&mut self, params: &Params) {
        let n = usize::from(params.value_nonzero_or(0, 1));
        self.kitty_stack().pop(n);
        self.sync_kitty_flags();
    }

    /// `CSI = flags ; mode u`: modify the active entry.
    pub(crate) fn kitty_keyboard_set(&mut self, params: &Params) {
        let f = flags(params.value_or(0, 0));
        let mode = params.value_or(1, 1);
        self.kitty_stack().modify(f, mode);
        self.sync_kitty_flags();
    }

    /// `CSI ? u`: report the active flags as `CSI ? flags u`.
    pub(crate) fn kitty_keyboard_query(&mut self) {
        let bits = self.keyboard.kitty.bits();
        self.reply(format!("\x1b[?{bits}u"));
    }

    /// XTMODKEYS (`CSI > Pp ; Pv m`): only `Pp = 4` (modifyOtherKeys, 0–2)
    /// is supported. Without parameters every resource is reset; an
    /// omitted value resets that resource.
    pub(crate) fn set_modify_keys(&mut self, params: &Params) {
        match params.value(0) {
            None => self.keyboard.modify_other_keys = 0,
            Some(4) => {
                // Values outside 0–2 are invalid and ignored.
                if let Ok(v @ 0..=2) = u8::try_from(params.value_or(1, 0)) {
                    self.keyboard.modify_other_keys = v;
                }
            }
            Some(other) => log::trace!("unhandled XTMODKEYS resource {other}"),
        }
    }

    /// XTMODKEYS reset (`CSI > Pp n`): back to the initial value.
    pub(crate) fn reset_modify_keys(&mut self, params: &Params) {
        if matches!(params.value(0), None | Some(4)) {
            self.keyboard.modify_other_keys = 0;
        }
    }

    /// XTQMODKEYS (`CSI ? Pp m`): report `CSI > 4 ; Pv m`.
    pub(crate) fn query_modify_keys(&mut self, params: &Params) {
        if params.value(0) == Some(4) {
            let v = self.keyboard.modify_other_keys;
            self.reply(format!("\x1b[>4;{v}m"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(bits: u8) -> KittyKeyboardFlags {
        KittyKeyboardFlags::from_bits_truncate(bits)
    }

    #[test]
    fn push_pop() {
        let mut s = KittyFlagStack::default();
        assert_eq!(s.current(), f(0));
        s.push(f(1));
        s.push(f(3));
        assert_eq!(s.current(), f(3));
        s.pop(1);
        assert_eq!(s.current(), f(1));
        s.pop(5);
        assert_eq!(s.current(), f(0));
    }

    #[test]
    fn full_stack_drops_oldest() {
        let mut s = KittyFlagStack::default();
        for i in 0..10 {
            s.push(f(i));
        }
        assert_eq!(s.current(), f(9));
        s.pop(7);
        assert_eq!(s.current(), f(2), "0 and 1 were dropped");
        s.pop(1);
        assert_eq!(s.current(), f(0));
    }

    #[test]
    fn modify_modes() {
        let mut s = KittyFlagStack::default();
        s.modify(f(5), 1);
        assert_eq!(s.current(), f(5));
        s.modify(f(2), 2);
        assert_eq!(s.current(), f(7));
        s.modify(f(1), 3);
        assert_eq!(s.current(), f(6));
        s.modify(f(31), 9);
        assert_eq!(s.current(), f(6), "unknown mode is ignored");
        s.pop(1);
        assert_eq!(s.current(), f(0), "modify on empty created one entry");
    }
}
