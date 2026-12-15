//! The commands run from the palette last, most recent first: with an
//! empty query they come first.

/// Most commands remembered.
pub const MAX_RECENT: usize = 20;

/// Longest action name kept, in bytes (the real ones are far shorter).
const MAX_NAME: usize = 64;

/// The config names of the actions run from the palette last, most
/// recent first, each once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentCommands {
    names: Vec<String>,
}

impl RecentCommands {
    /// No commands run yet.
    pub fn new() -> RecentCommands {
        RecentCommands::default()
    }

    /// The names, most recent first.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The action `name` ran: it goes on top. Returns whether that
    /// changed the list.
    pub fn record(&mut self, name: &str) -> bool {
        if name.is_empty() || name.len() > MAX_NAME {
            return false;
        }
        if self.names.first().is_some_and(|n| n == name) {
            return false;
        }
        self.names.retain(|n| n != name);
        self.names.insert(0, name.to_owned());
        self.names.truncate(MAX_RECENT);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_run_goes_on_top_once() {
        let mut recent = RecentCommands::new();
        assert!(recent.record("new_tab"));
        assert!(recent.record("split_right"));
        assert!(!recent.record("split_right"), "already on top");
        assert!(recent.record("new_tab"));
        assert_eq!(recent.names(), ["new_tab", "split_right"]);
        assert!(!recent.record(""));
        assert!(!recent.record(&"x".repeat(MAX_NAME + 1)));
    }

    #[test]
    fn only_the_most_recent_are_kept() {
        let mut recent = RecentCommands::new();
        for i in 0..MAX_RECENT + 5 {
            recent.record(&format!("action_{i}"));
        }
        assert_eq!(recent.names().len(), MAX_RECENT);
        assert_eq!(recent.names()[0], format!("action_{}", MAX_RECENT + 4));
        assert_eq!(recent.names()[MAX_RECENT - 1], "action_5");
    }
}
