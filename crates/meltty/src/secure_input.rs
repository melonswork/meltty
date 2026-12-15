//! Secure keyboard entry (macOS): while it is on and a meltty window has
//! the keyboard focus, other programs cannot read what is typed (event
//! taps, keyloggers). Like iTerm2's, it is switched off whenever meltty
//! loses the focus, so it never blocks typing elsewhere.

use crate::platform;

/// Text put before window titles while secure keyboard entry is on.
pub const TITLE_MARK: &str = "[secure]";

/// The switch and its effect.
#[derive(Debug, Default)]
pub struct SecureInput {
    /// The user turned it on.
    wanted: bool,
    /// The system's secure input is enabled by meltty right now.
    active: bool,
    /// A meltty window has the keyboard focus.
    focused: bool,
}

impl SecureInput {
    /// Whether the user turned it on.
    pub fn is_on(&self) -> bool {
        self.wanted
    }

    /// Turn it on or off. Returns whether it is on afterwards: it stays
    /// off where the system has no secure keyboard entry.
    pub fn toggle(&mut self) -> bool {
        if !self.wanted && !platform::HAS_SECURE_INPUT {
            log::info!("secure keyboard entry is only available on macOS");
            return false;
        }
        self.wanted = !self.wanted;
        log::info!(
            "secure keyboard entry {}",
            if self.wanted { "on" } else { "off" }
        );
        self.apply();
        self.wanted
    }

    /// A meltty window gained (`true`) or every one lost the focus.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.apply();
    }

    fn apply(&mut self) {
        let want = self.wanted && self.focused;
        if want != self.active {
            platform::set_secure_input(want);
            self.active = want;
        }
    }
}

impl Drop for SecureInput {
    fn drop(&mut self) {
        if self.active {
            platform::set_secure_input(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_while_focused() {
        let mut s = SecureInput::default();
        if !platform::HAS_SECURE_INPUT {
            assert!(!s.toggle());
            return;
        }
        // Not focused (a test has no window): turning it on changes
        // nothing in the system yet.
        assert!(s.toggle());
        assert!(s.is_on());
        assert!(!s.active);
        assert!(!s.toggle());
        assert!(!s.active);
    }
}
