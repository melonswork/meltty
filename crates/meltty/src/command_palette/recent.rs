//! The commands run from the palette last, most recent first: with an
//! empty query they come first.
//!
//! They are remembered across restarts in `command-history.json` in the
//! state directory, next to the session (or the file
//! [`RECENT_FILE_ENV`] names): action names only, nothing typed. The file
//! is read when the palette first opens, as untrusted input (size capped,
//! names checked against the actions there are), and written atomically
//! after each command, merged with what other meltty processes wrote
//! since. Scripted runs leave the user's file alone.

use std::io::Read;
use std::path::{Path, PathBuf};

use meltty_config::Action;
use serde::{Deserialize, Serialize};

use crate::platform;
use crate::state_file::{open_regular, write_file};

/// Most commands remembered.
pub const MAX_RECENT: usize = 20;

/// Environment variable naming the file (also used by scripted runs,
/// which otherwise keep the list in memory only).
pub const RECENT_FILE_ENV: &str = "MELTTY_COMMAND_HISTORY_FILE";

/// Longest action name kept, in bytes (the real ones are far shorter).
const MAX_NAME: usize = 64;

/// Biggest file read; anything bigger is not a list of [`MAX_RECENT`]
/// names.
const MAX_FILE_BYTES: u64 = 16 * 1024;

/// Version of the file's format.
const VERSION: u32 = 1;

/// The file's contents.
#[derive(Debug, Serialize, Deserialize)]
struct Saved {
    version: u32,
    recent: Vec<String>,
}

/// The config names of the actions run from the palette last, most
/// recent first, each once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentCommands {
    names: Vec<String>,
    /// Where they are kept; `None`: in memory only.
    path: Option<PathBuf>,
    /// Whether the file was read.
    loaded: bool,
}

impl RecentCommands {
    /// No commands run yet, kept in memory only.
    pub fn new() -> RecentCommands {
        RecentCommands::default()
    }

    /// The commands kept in the file at `path`, read when first needed.
    pub fn in_file(path: Option<PathBuf>) -> RecentCommands {
        RecentCommands {
            names: Vec::new(),
            path,
            loaded: false,
        }
    }

    /// The names, most recent first.
    pub fn names(&mut self) -> &[String] {
        if !self.loaded {
            self.loaded = true;
            self.reload();
        }
        &self.names
    }

    /// Take the file's list, if it has a good one.
    fn reload(&mut self) {
        if let Some(names) = self.path.as_deref().and_then(load) {
            self.names = names;
        }
    }

    /// The action `name` ran: it goes on top (and into the file). Returns
    /// whether that changed the list.
    pub fn record(&mut self, name: &str) -> bool {
        if !valid(name) {
            return false;
        }
        // What other processes saved since counts too.
        self.loaded = true;
        self.reload();
        if self.names.first().is_some_and(|n| n == name) {
            return false;
        }
        self.names.retain(|n| n != name);
        self.names.insert(0, name.to_owned());
        self.names.truncate(MAX_RECENT);
        if let Some(path) = &self.path {
            save(path, &self.names);
        }
        true
    }
}

/// Where the list is kept: the file [`RECENT_FILE_ENV`] names (`env`),
/// else, except in scripted runs (`background`), `command-history.json`
/// in the state directory (`state_dir`). `None`: in memory only.
pub fn file_path(
    env: Option<PathBuf>,
    background: bool,
    state_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    match env.filter(|p| !p.as_os_str().is_empty()) {
        Some(path) => Some(path),
        None if background => None,
        None => Some(state_dir?.join("command-history.json")),
    }
}

/// [`file_path`] for this process.
pub fn default_path(background: bool) -> Option<PathBuf> {
    let env = std::env::var_os(RECENT_FILE_ENV).map(PathBuf::from);
    file_path(env, background, platform::state_dir())
}

/// Whether `name` could be an action's name.
fn valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME
}

/// The names in the file at `path`: `None` if it is missing, not a
/// regular file, too big or not such a list (logged); unknown actions and
/// repeats are dropped.
fn load(path: &Path) -> Option<Vec<String>> {
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("command history: cannot read {}: {e}", path.display());
            return None;
        }
    };
    let mut text = Vec::new();
    if let Err(e) = file.take(MAX_FILE_BYTES + 1).read_to_end(&mut text) {
        log::warn!("command history: cannot read {}: {e}", path.display());
        return None;
    }
    if text.len() as u64 > MAX_FILE_BYTES {
        log::warn!(
            "command history: {} is larger than {MAX_FILE_BYTES} bytes; ignored",
            path.display()
        );
        return None;
    }
    let saved: Saved = match serde_json::from_slice(&text) {
        Ok(saved) => saved,
        Err(e) => {
            log::warn!("command history: {} is ignored: {e}", path.display());
            return None;
        }
    };
    if saved.version != VERSION {
        log::warn!(
            "command history: {} has version {}, not {VERSION}; ignored",
            path.display(),
            saved.version
        );
        return None;
    }
    let mut names: Vec<String> = Vec::new();
    for name in saved.recent {
        if names.len() == MAX_RECENT {
            break;
        }
        if valid(&name) && Action::from_name(&name).is_some() && !names.contains(&name) {
            names.push(name);
        }
    }
    Some(names)
}

/// Write `names` to the file at `path` (logged if it fails).
fn save(path: &Path, names: &[String]) {
    let saved = Saved {
        version: VERSION,
        recent: names.to_vec(),
    };
    let text = match serde_json::to_string(&saved) {
        Ok(text) => text,
        Err(e) => {
            log::warn!("command history: cannot encode: {e}");
            return;
        }
    };
    if let Err(e) = write_file(path, &text) {
        log::warn!("command history: cannot write {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "meltty-recent-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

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

    #[test]
    fn the_list_survives_a_restart_and_merges_with_other_processes() {
        let dir = temp_dir("restart");
        let path = dir.join("state/command-history.json");
        let mut first = RecentCommands::in_file(Some(path.clone()));
        assert!(first.names().is_empty(), "no file yet");
        first.record("new_tab");
        first.record("split_right");
        let mut second = RecentCommands::in_file(Some(path.clone()));
        assert_eq!(second.names(), ["split_right", "new_tab"]);
        // Another process ran one meanwhile: both count.
        first.record("find");
        second.record("copy_mode");
        let mut third = RecentCommands::in_file(Some(path.clone()));
        assert_eq!(
            third.names(),
            ["copy_mode", "find", "split_right", "new_tab"]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_file_is_ignored() {
        let dir = temp_dir("corrupt");
        let path = dir.join("command-history.json");
        let names = |text: &[u8]| {
            std::fs::write(&path, text).unwrap();
            RecentCommands::in_file(Some(path.clone())).names().to_vec()
        };
        assert!(names(b"not json").is_empty());
        assert!(names(b"{\"version\":2,\"recent\":[\"new_tab\"]}").is_empty());
        assert!(names(b"{\"recent\":[\"new_tab\"]}").is_empty());
        let mut big = b"{\"version\":1,\"recent\":[\"new_tab\"".to_vec();
        big.extend(std::iter::repeat_n(b' ', MAX_FILE_BYTES as usize));
        big.extend(b"]}");
        assert!(names(&big).is_empty(), "too big");
        // Unknown actions, repeats and the overflow are dropped.
        let mut many: Vec<String> = vec!["new_tab".into(), "rm -rf".into(), "new_tab".into()];
        many.extend(Action::simple().map(|a| a.name().to_owned()));
        let text = serde_json::to_string(&Saved {
            version: 1,
            recent: many,
        })
        .unwrap();
        let loaded = names(text.as_bytes());
        assert_eq!(loaded.len(), MAX_RECENT);
        assert_eq!(loaded[..2], ["new_tab", "split_right"]);
        // A corrupt file is replaced by the next command.
        std::fs::write(&path, b"garbage").unwrap();
        let mut recent = RecentCommands::in_file(Some(path.clone()));
        assert!(recent.names().is_empty());
        recent.record("find");
        assert_eq!(RecentCommands::in_file(Some(path)).names(), ["find"]);
        // A directory where the file should be reads as nothing, and
        // recording still works in memory.
        let path = dir.join("a-directory");
        std::fs::create_dir_all(&path).unwrap();
        let mut recent = RecentCommands::in_file(Some(path));
        assert!(recent.names().is_empty());
        assert!(recent.record("new_tab"));
        assert!(recent.record("split_right"));
        assert_eq!(recent.names(), ["split_right", "new_tab"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scripted_runs_keep_it_in_memory_unless_told_where() {
        let state = Some(PathBuf::from("/state"));
        let named = Some(PathBuf::from("/tmp/history.json"));
        assert_eq!(
            file_path(None, false, state.clone()),
            Some(PathBuf::from("/state/command-history.json"))
        );
        assert_eq!(file_path(None, true, state.clone()), None);
        assert_eq!(file_path(named.clone(), true, state.clone()), named);
        assert_eq!(file_path(Some(PathBuf::new()), true, state), None);
        assert_eq!(file_path(None, false, None), None);
    }
}
