//! Live reload: watch the config file and deliver each change.
//!
//! The watcher observes the file's *directory*, not the file, because
//! editors save by writing a new file and renaming it over the old one
//! (which would orphan a watch on the file itself). If the directory does
//! not exist yet, the nearest existing ancestor is watched and the watch
//! moves down as directories appear, so a config created later is picked
//! up too. When the config is a symlink (dotfile managers), the target's
//! directory is watched as well.
//!
//! Events are debounced: the file is re-read [`DEBOUNCE`] after the last
//! event of a burst, and a new config is delivered only when the file's
//! contents actually changed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{AccessKind, EventKindMask};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::load::{ConfigError, LoadedConfig, parse_for, read_config_file};
use crate::platform::Platform;

/// Quiet time after the last file system event before the file is re-read.
pub const DEBOUNCE: Duration = Duration::from_millis(100);

/// Longest delay between the first event of a burst and the re-read, so a
/// file that keeps changing is still picked up.
const MAX_DELAY: Duration = Duration::from_millis(500);

/// What a [`ConfigWatcher`] delivers: the new configuration (with its
/// diagnostics), or why the file could not be used. On an error, keep
/// running with the previous configuration.
pub type ConfigUpdate = Result<LoadedConfig, ConfigError>;

/// The watcher could not be started.
#[derive(Debug, thiserror::Error)]
pub enum WatchError {
    /// The file system notification backend failed.
    #[error("cannot watch the config file: {0}")]
    Notify(#[from] notify::Error),
    /// The watcher thread could not be started.
    #[error("cannot start the config watcher thread: {0}")]
    Thread(#[from] io::Error),
    /// Neither the config file's directory nor any of its ancestors exist.
    #[error("no existing directory to watch for {}", .0.display())]
    NoDirectory(PathBuf),
}

/// Watches the config file on a background thread and calls a callback
/// with every new version.
///
/// Dropping the watcher stops the thread; the callback is not called after
/// `drop` returns (unless the watcher is dropped from inside the callback).
///
/// ```no_run
/// use meltty_config::{Platform, watch::ConfigWatcher};
///
/// let path = meltty_config::default_config_path().unwrap();
/// let _watcher = ConfigWatcher::spawn(path, Platform::current(), |update| match update {
///     Ok(loaded) => { /* apply loaded.config, show loaded.diagnostics */ }
///     Err(error) => log::error!("{error}"),
/// })?;
/// # Ok::<(), meltty_config::watch::WatchError>(())
/// ```
#[derive(Debug)]
pub struct ConfigWatcher {
    path: PathBuf,
    tx: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

enum Msg {
    /// Something happened in a watched directory.
    Event,
    /// The watcher is being dropped.
    Stop,
}

impl ConfigWatcher {
    /// Start watching `path` (made absolute). `on_change` runs on the
    /// watcher thread each time the file's contents change, including when
    /// it is created (delivering the parsed file) or deleted (delivering
    /// the defaults). The current contents at the time of the call are the
    /// baseline and are not delivered.
    ///
    /// To not miss an edit made during startup, spawn the watcher before
    /// loading the config the first time; at worst the same config is then
    /// delivered once more.
    pub fn spawn<F>(
        path: impl Into<PathBuf>,
        platform: Platform,
        on_change: F,
    ) -> Result<ConfigWatcher, WatchError>
    where
        F: FnMut(ConfigUpdate) + Send + 'static,
    {
        let path = path.into();
        let path = std::path::absolute(&path).unwrap_or(path);
        let (tx, rx) = mpsc::channel();
        let event_tx = tx.clone();
        let handler = move |event: notify::Result<notify::Event>| {
            match event {
                // Our own reads must not trigger re-reads.
                Ok(event) if matches!(event.kind, EventKind::Access(AccessKind::Open(_))) => return,
                Ok(_) => {}
                // An overflowed or failed backend: re-check to be safe.
                Err(e) => log::warn!("config watcher: {e}"),
            }
            let _ = event_tx.send(Msg::Event);
        };
        let notify_config = notify::Config::default()
            .with_event_kinds(EventKindMask::CORE | EventKindMask::ACCESS_CLOSE);
        let mut watcher = RecommendedWatcher::new(handler, notify_config)?;
        let mut state = State {
            last: Snapshot::read(&path),
            path: path.clone(),
            platform,
            watched: Vec::new(),
        };
        state.rearm(&mut watcher);
        if state.watched.is_empty() {
            return Err(WatchError::NoDirectory(path));
        }
        let thread = thread::Builder::new()
            .name("meltty-config-watcher".to_owned())
            .spawn(move || run(watcher, state, rx, on_change))?;
        Ok(ConfigWatcher {
            path,
            tx,
            thread: Some(thread),
        })
    }

    /// The watched config file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            // A panic in the callback already ended the thread; nothing to
            // report here.
            let _ = thread.join();
        }
    }
}

/// The watcher thread: debounce events, re-arm watches, re-read the file.
fn run<F: FnMut(ConfigUpdate)>(
    mut watcher: RecommendedWatcher,
    mut state: State,
    rx: Receiver<Msg>,
    mut on_change: F,
) {
    loop {
        match rx.recv() {
            Ok(Msg::Event) => {}
            Ok(Msg::Stop) | Err(_) => return,
        }
        let first = Instant::now();
        let mut deadline = first + DEBOUNCE;
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match rx.recv_timeout(deadline - now) {
                Ok(Msg::Event) => deadline = (Instant::now() + DEBOUNCE).min(first + MAX_DELAY),
                Err(RecvTimeoutError::Timeout) => break,
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        // Re-arm before reading, so a file created between the directory
        // appearing and the new watch is still seen.
        state.rearm(&mut watcher);
        if let Some(update) = state.check() {
            on_change(update);
        }
    }
}

/// What the file looked like at the last check.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Snapshot {
    Missing,
    Contents(String),
    /// Unreadable; the error message, so the same error is reported once.
    Unreadable(String),
}

impl Snapshot {
    fn read(path: &Path) -> Snapshot {
        Snapshot::from_result(&read_config_file(path))
    }

    fn from_result(result: &Result<Option<String>, ConfigError>) -> Snapshot {
        match result {
            Ok(None) => Snapshot::Missing,
            Ok(Some(src)) => Snapshot::Contents(src.clone()),
            Err(e) => Snapshot::Unreadable(e.to_string()),
        }
    }
}

struct State {
    path: PathBuf,
    platform: Platform,
    /// Directories currently watched (canonical).
    watched: Vec<PathBuf>,
    last: Snapshot,
}

impl State {
    /// Watch exactly the directories [`dirs_to_watch`] names now.
    fn rearm(&mut self, watcher: &mut RecommendedWatcher) {
        let wanted = dirs_to_watch(&self.path);
        self.watched.retain(|dir| {
            if wanted.contains(dir) {
                return true;
            }
            // Fails when the directory is gone, which removed the watch.
            let _ = watcher.unwatch(dir);
            false
        });
        for dir in wanted {
            if self.watched.contains(&dir) {
                continue;
            }
            match watcher.watch(&dir, RecursiveMode::NonRecursive) {
                Ok(()) => self.watched.push(dir),
                Err(e) => log::warn!("config watcher: cannot watch {}: {e}", dir.display()),
            }
        }
    }

    /// Re-read the file; the update to deliver if its contents changed.
    fn check(&mut self) -> Option<ConfigUpdate> {
        let read = read_config_file(&self.path);
        let snapshot = Snapshot::from_result(&read);
        if snapshot == self.last {
            return None;
        }
        self.last = snapshot;
        Some(match read {
            Ok(None) => Ok(LoadedConfig::defaults(self.platform)),
            Ok(Some(src)) => parse_for(&src, self.platform).map_err(|e| e.with_path(&self.path)),
            Err(e) => Err(e),
        })
    }
}

/// The directories whose changes can affect `file`: its directory (or the
/// nearest existing ancestor while it does not exist) and, for a symlink,
/// the directory of the link's target. Canonical paths, no duplicates.
fn dirs_to_watch(file: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d.is_dir() {
            dirs.push(fs::canonicalize(d).unwrap_or_else(|_| d.to_owned()));
            break;
        }
        dir = d.parent();
    }
    if let Ok(target) = fs::canonicalize(file)
        && let Some(parent) = target.parent()
        && !dirs.iter().any(|d| d == parent)
    {
        dirs.push(parent.to_owned());
    }
    dirs
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use super::*;

    /// Generous: file system notifications can be slow on a loaded machine.
    const TIMEOUT: Duration = Duration::from_secs(10);

    struct Harness {
        dir: tempfile::TempDir,
        path: PathBuf,
        updates: Receiver<ConfigUpdate>,
        watcher: Option<ConfigWatcher>,
    }

    impl Harness {
        /// A watcher on `<tmp>/<relative>`.
        fn new(relative: &str, initial: Option<&str>) -> Harness {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(relative);
            if let Some(src) = initial {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, src).unwrap();
            }
            Harness::watch(dir, path)
        }

        fn watch(dir: tempfile::TempDir, path: PathBuf) -> Harness {
            let (tx, updates) = mpsc::channel();
            let watcher = ConfigWatcher::spawn(&path, Platform::Linux, move |update| {
                let _ = tx.send(update);
            })
            .unwrap();
            // Let the backend settle so the test's first write is seen as
            // a change rather than racing the watch setup.
            thread::sleep(Duration::from_millis(50));
            Harness {
                dir,
                path,
                updates,
                watcher: Some(watcher),
            }
        }

        fn next(&self) -> LoadedConfig {
            self.updates
                .recv_timeout(TIMEOUT)
                .expect("no config update delivered")
                .expect("config failed to load")
        }

        fn next_err(&self) -> ConfigError {
            match self.updates.recv_timeout(TIMEOUT) {
                Ok(Err(e)) => e,
                Ok(Ok(c)) => panic!("expected an error, got {c:?}"),
                Err(e) => panic!("no update: {e}"),
            }
        }

        /// Assert nothing more is delivered for a while.
        fn quiet(&self) {
            let wait = DEBOUNCE * 4;
            if let Ok(update) = self.updates.recv_timeout(wait) {
                panic!("unexpected update {update:?}");
            }
        }
    }

    fn size(loaded: &LoadedConfig) -> f32 {
        loaded.config.font.size
    }

    #[test]
    fn delivers_in_place_writes() {
        let h = Harness::new("meltty.toml", Some("[font]\nsize = 12\n"));
        fs::write(&h.path, "[font]\nsize = 13\n").unwrap();
        assert_eq!(size(&h.next()), 13.0);
        fs::write(&h.path, "[font]\nsize = 14\n").unwrap();
        assert_eq!(size(&h.next()), 14.0);
        h.quiet();
    }

    #[test]
    fn survives_rename_style_saves() {
        let h = Harness::new("meltty.toml", Some("[font]\nsize = 12\n"));
        for (i, size_pt) in [15, 16, 17].into_iter().enumerate() {
            // Write a temporary file next to it, then rename over it, as
            // most editors do. The original inode is gone each time.
            let tmp = h.dir.path().join(format!(".meltty.toml.swp{i}"));
            fs::write(&tmp, format!("[font]\nsize = {size_pt}\n")).unwrap();
            fs::rename(&tmp, &h.path).unwrap();
            assert_eq!(size(&h.next()), size_pt as f32);
        }
        // vim with `backupcopy=no`: move the original away, write anew.
        fs::rename(&h.path, h.dir.path().join("meltty.toml~")).unwrap();
        fs::write(&h.path, "[font]\nsize = 18\n").unwrap();
        assert_eq!(size(&h.next()), 18.0);
        h.quiet();
    }

    #[test]
    fn picks_up_a_file_created_later_in_a_missing_directory() {
        let h = Harness::new("config/meltty/meltty.toml", None);
        let parent = h.path.parent().unwrap();
        fs::create_dir(parent.parent().unwrap()).unwrap();
        thread::sleep(DEBOUNCE * 3);
        fs::create_dir(parent).unwrap();
        thread::sleep(DEBOUNCE * 3);
        fs::write(&h.path, "[font]\nsize = 20\n").unwrap();
        assert_eq!(size(&h.next()), 20.0);
        // And the watch is now on the file's own directory.
        fs::write(&h.path, "[font]\nsize = 21\n").unwrap();
        assert_eq!(size(&h.next()), 21.0);
    }

    #[test]
    fn picks_up_a_file_created_at_once_with_its_directories() {
        let h = Harness::new("a/b/c/meltty.toml", None);
        fs::create_dir_all(h.path.parent().unwrap()).unwrap();
        fs::write(&h.path, "[font]\nsize = 23\n").unwrap();
        assert_eq!(size(&h.next()), 23.0);
        fs::write(&h.path, "[font]\nsize = 24\n").unwrap();
        assert_eq!(size(&h.next()), 24.0);
    }

    #[test]
    fn unchanged_contents_are_not_redelivered() {
        let src = "[font]\nsize = 12\n";
        let h = Harness::new("meltty.toml", Some(src));
        fs::write(&h.path, src).unwrap();
        // An unrelated file in the same directory.
        fs::write(h.dir.path().join("other.txt"), "x").unwrap();
        h.quiet();
        fs::write(&h.path, "[font]\nsize = 30\n").unwrap();
        assert_eq!(size(&h.next()), 30.0);
    }

    #[test]
    fn bursts_are_debounced() {
        let h = Harness::new("meltty.toml", Some(""));
        for pt in 10..20 {
            fs::write(&h.path, format!("[font]\nsize = {pt}\n")).unwrap();
        }
        let mut last = h.next();
        let mut count = 1;
        while let Ok(update) = h.updates.recv_timeout(DEBOUNCE * 4) {
            last = update.unwrap();
            count += 1;
        }
        assert_eq!(size(&last), 19.0);
        assert!(count < 10, "{count} updates for one burst");
    }

    #[test]
    fn errors_and_deletion_are_delivered() {
        let h = Harness::new("meltty.toml", Some("[font]\nsize = 12\n"));
        fs::write(&h.path, "[font\n").unwrap();
        let err = h.next_err();
        assert!(matches!(err, ConfigError::Syntax { .. }), "{err}");
        assert_eq!(err.path(), Some(h.path.as_path()));
        fs::write(&h.path, "[font]\nsize = 9\n").unwrap();
        assert_eq!(size(&h.next()), 9.0);
        fs::remove_file(&h.path).unwrap();
        assert_eq!(h.next(), LoadedConfig::defaults(Platform::Linux));
    }

    #[cfg(unix)]
    #[test]
    fn follows_symlinked_configs() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles");
        let config = dir.path().join("config");
        fs::create_dir(&dotfiles).unwrap();
        fs::create_dir(&config).unwrap();
        let target = dotfiles.join("meltty.toml");
        fs::write(&target, "[font]\nsize = 12\n").unwrap();
        let link = config.join("meltty.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let h = Harness::watch(dir, link);
        // Editing the target, even by rename, is seen through the link.
        let tmp = dotfiles.join("meltty.toml.tmp");
        fs::write(&tmp, "[font]\nsize = 22\n").unwrap();
        fs::rename(&tmp, &target).unwrap();
        assert_eq!(size(&h.next()), 22.0);
    }

    #[test]
    fn drop_stops_the_thread() {
        let mut h = Harness::new("meltty.toml", Some(""));
        assert_eq!(h.watcher.as_ref().unwrap().path(), h.path);
        drop(h.watcher.take());
        // The callback (and its sender) went away with the thread.
        assert_eq!(
            h.updates.recv_timeout(TIMEOUT).unwrap_err(),
            RecvTimeoutError::Disconnected
        );
    }

    #[test]
    fn dirs_to_watch_walks_up_to_an_existing_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let file = dir.path().join("a/b/meltty.toml");
        assert_eq!(dirs_to_watch(&file), std::slice::from_ref(&root));
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        assert_eq!(dirs_to_watch(&file), [root.join("a/b")]);
    }
}
