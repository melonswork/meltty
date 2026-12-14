//! The platform whose defaults apply.

use std::fmt;

/// An operating system family with its own defaults (keybindings, fonts,
/// modifier keys).
///
/// Defaults are produced by functions taking a `Platform` so that both
/// tables can be built and tested on either OS. Everything that is not
/// macOS (Linux, the BSDs) uses the [`Platform::Linux`] defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Platform {
    /// macOS: Command-key shortcuts, natural text editing keys.
    MacOs,
    /// Linux and other Unix systems: Terminator shortcuts.
    Linux,
}

impl Platform {
    /// Every platform, in documentation order.
    pub const ALL: [Platform; 2] = [Platform::MacOs, Platform::Linux];

    /// The platform this binary was built for.
    pub const fn current() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }

    /// Human-readable name (`"macOS"`, `"Linux"`).
    pub const fn name(self) -> &'static str {
        match self {
            Platform::MacOs => "macOS",
            Platform::Linux => "Linux",
        }
    }

    /// The config key used for platform-specific tables (`"macos"`,
    /// `"linux"`), as in `[keybindings.macos]`.
    pub const fn key(self) -> &'static str {
        match self {
            Platform::MacOs => "macos",
            Platform::Linux => "linux",
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_matches_target_os() {
        let expected = if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        };
        assert_eq!(Platform::current(), expected);
    }

    #[test]
    fn names_and_keys() {
        assert_eq!(Platform::MacOs.to_string(), "macOS");
        assert_eq!(Platform::Linux.key(), "linux");
    }
}
