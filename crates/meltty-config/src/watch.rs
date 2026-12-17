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
//!
//! Theme files count too: the `themes` directory next to the config file
//! and the directories of the theme files the config named are watched,
//! and a change there re-reads the config, delivered when the result
//! differs (a theme edited, or a missing theme file created). A directory
//! watched only after a read (that of a theme file the config just named,
//! a `themes` directory moved in, swapped for another, or deleted and made
//! again) is read again once watched, since what changed in it before had
//! no event.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{AccessKind, EventKindMask};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::load::{ConfigError, LoadedConfig, parse_at, read_config_file};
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
    /// Something happened in a watched directory: to these paths, or
    /// `None` when the backend lost track.
    Event(Option<Vec<PathBuf>>),
    /// The watcher is being dropped.
    Stop,
}

impl ConfigWatcher {
    /// Start watching `path` (made absolute). `on_change` runs on the
    /// watcher thread each time the file's contents change, including when
    /// it is created (delivering the parsed file) or deleted (delivering
    /// the defaults). The current contents at the time of the call, those
    /// of the theme files the config names included, are the baseline and
    /// are not delivered; reading them means reading and parsing the
    /// config once here.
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
        ConfigWatcher::spawn_after(path.into(), platform, || {}, on_change)
    }

    /// [`ConfigWatcher::spawn`], the thread running `first` before it does
    /// anything else: the tests stand for a thread that starts late with
    /// it.
    fn spawn_after<F>(
        path: PathBuf,
        platform: Platform,
        first: impl FnOnce() + Send + 'static,
        on_change: F,
    ) -> Result<ConfigWatcher, WatchError>
    where
        F: FnMut(ConfigUpdate) + Send + 'static,
    {
        let path = std::path::absolute(&path).unwrap_or(path);
        let (tx, rx) = mpsc::channel();
        let event_tx = tx.clone();
        let handler = move |event: notify::Result<notify::Event>| {
            let paths = match event {
                // Our own reads must not trigger re-reads.
                Ok(event) if matches!(event.kind, EventKind::Access(AccessKind::Open(_))) => return,
                Ok(event) => Some(event.paths),
                // An overflowed or failed backend: re-check to be safe.
                Err(e) => {
                    log::warn!("config watcher: {e}");
                    None
                }
            };
            let _ = event_tx.send(Msg::Event(paths));
        };
        let notify_config = notify::Config::default()
            .with_event_kinds(EventKindMask::CORE | EventKindMask::ACCESS_CLOSE);
        let mut watcher = RecommendedWatcher::new(handler, notify_config)?;
        let mut state = State {
            last: Snapshot::read(&path),
            path: path.clone(),
            platform,
            watched: Vec::new(),
            loaded: None,
            theme_dirs: Vec::new(),
        };
        // The theme files the config names, watched too, and what a theme
        // change is compared with. Read here rather than on the watcher
        // thread, which may get to it only after an edit that the
        // caller's own load, right after this call, did not see: that
        // edit would be the baseline, never delivered.
        state.prime();
        state.rearm(&mut watcher);
        if state.watched.is_empty() {
            return Err(WatchError::NoDirectory(path));
        }
        let thread = thread::Builder::new()
            .name("meltty-config-watcher".to_owned())
            .spawn(move || {
                first();
                run(watcher, state, rx, on_change);
            })?;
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
    let mut unseen = false;
    loop {
        let mut touched = Touched::default();
        if unseen {
            // A directory was watched only after the last read: what
            // changed in it in between has no event, so look at
            // everything, after the usual quiet time (a write in progress
            // is then read whole).
            touched.add(None);
        } else {
            match rx.recv() {
                Ok(Msg::Event(paths)) => touched.add(paths),
                Ok(Msg::Stop) | Err(_) => return,
            }
        }
        let first = Instant::now();
        let mut deadline = first + DEBOUNCE;
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match rx.recv_timeout(deadline - now) {
                Ok(Msg::Event(paths)) => {
                    touched.add(paths);
                    deadline = (Instant::now() + DEBOUNCE).min(first + MAX_DELAY);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        // Re-arm before reading, so a file created between the directory
        // appearing and the new watch is still seen; that goes for theme
        // files too (a `themes` directory moved in whole), so a newly
        // watched directory counts as changed throughout.
        if state.rearm(&mut watcher) {
            touched.add(None);
        }
        if let Some(update) = state.check(&touched) {
            on_change(update);
        }
        // The theme files of the new config are watched from now on. An
        // edit between the read above and a new watch has no event: look
        // again (above).
        unseen = state.rearm(&mut watcher);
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

/// The paths events were about during one debounce.
#[derive(Debug, Default)]
struct Touched {
    paths: Vec<PathBuf>,
    /// The backend lost track: anything may have changed.
    all: bool,
}

/// At most this many paths are kept per debounce; past it, anything may
/// have changed.
const MAX_TOUCHED: usize = 1024;

impl Touched {
    fn add(&mut self, paths: Option<Vec<PathBuf>>) {
        match paths {
            Some(paths) if self.paths.len() + paths.len() <= MAX_TOUCHED => {
                self.paths.extend(paths)
            }
            _ => self.all = true,
        }
    }

    /// Whether something in one of `dirs` (canonical) changed.
    fn any_in(&self, dirs: &[PathBuf]) -> bool {
        self.all
            || self.paths.iter().any(|p| {
                p.parent()
                    .map(|parent| fs::canonicalize(parent).unwrap_or_else(|_| parent.to_owned()))
                    .is_some_and(|parent| dirs.contains(&parent))
            })
    }
}

struct State {
    path: PathBuf,
    platform: Platform,
    /// Directories currently watched (canonical), and which directory
    /// each path named when its watch was added.
    watched: Vec<(PathBuf, Option<DirId>)>,
    last: Snapshot,
    /// The last config read, to tell whether a theme change changed it.
    loaded: Option<LoadedConfig>,
    /// The directories of theme files (canonical): `themes/` and those
    /// of the files the last config read.
    theme_dirs: Vec<PathBuf>,
}

impl State {
    /// Watch exactly the directories [`dirs_to_watch`] names now, and the
    /// theme directories. Whether a directory was added: changes made in
    /// it before its watch existed had no event. That includes another
    /// directory put in the place of a watched one (two renames swap a
    /// `themes` directory), whose watch follows the old one (inotify),
    /// and one deleted and made again, whose watch went with the old one
    /// (inotify again) though it may have the old one's inode number.
    fn rearm(&mut self, watcher: &mut RecommendedWatcher) -> bool {
        self.theme_dirs = theme_dirs(&self.path, self.loaded.as_ref());
        let mut wanted = dirs_to_watch(&self.path);
        for dir in &self.theme_dirs {
            if !wanted.contains(dir) {
                wanted.push(dir.clone());
            }
        }
        // What the backend still watches: it drops the watch of a deleted
        // directory. Where it cannot tell, every watch is taken as kept.
        let kept = watcher.watched_paths().ok();
        self.watched.retain(|(dir, id)| {
            let alive = kept
                .as_ref()
                .is_none_or(|kept| kept.iter().any(|w| w.path == *dir));
            if alive && wanted.contains(dir) && dir_id(dir) == *id {
                return true;
            }
            // Fails when the directory is gone, which removed the watch.
            let _ = watcher.unwatch(dir);
            false
        });
        let mut added = false;
        for dir in wanted {
            if self.watched.iter().any(|(watched, _)| *watched == dir) {
                continue;
            }
            // Before the watch: a directory swapped in between is then
            // told apart at the next re-arm, rather than never.
            let id = dir_id(&dir);
            match watcher.watch(&dir, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    self.watched.push((dir, id));
                    added = true;
                }
                Err(e) => log::warn!("config watcher: cannot watch {}: {e}", dir.display()),
            }
        }
        added
    }

    /// Parse the config as last read, without delivering it, to know its
    /// theme files and what a theme change is compared with.
    fn prime(&mut self) {
        self.loaded = match &self.last {
            Snapshot::Missing => Some(LoadedConfig::defaults(self.platform)),
            Snapshot::Contents(src) => parse_at(src, self.platform, &self.path).ok(),
            Snapshot::Unreadable(_) => None,
        };
    }

    /// Re-read the file; the update to deliver if its contents changed,
    /// or if a theme file changed what it gives.
    fn check(&mut self, touched: &Touched) -> Option<ConfigUpdate> {
        let read = read_config_file(&self.path);
        let snapshot = Snapshot::from_result(&read);
        let themes = touched.any_in(&self.theme_dirs);
        if snapshot == self.last && !themes {
            return None;
        }
        let changed = snapshot != self.last;
        self.last = snapshot;
        let update = match read {
            Ok(None) => Ok(LoadedConfig::defaults(self.platform)),
            Ok(Some(src)) => parse_at(&src, self.platform, &self.path),
            Err(e) => Err(e),
        };
        if let Ok(loaded) = &update {
            // Only a theme changed: deliver if the config is different
            // (the first time there is nothing to compare with).
            if !changed && self.loaded.as_ref() == Some(loaded) {
                return None;
            }
            self.loaded = Some(loaded.clone());
        } else if !changed {
            return None;
        }
        Some(update)
    }
}

/// The theme directories for the config file `file` (canonical, existing
/// ones): `themes/` next to it and those of the theme files `loaded`
/// named.
fn theme_dirs(file: &Path, loaded: Option<&LoadedConfig>) -> Vec<PathBuf> {
    let themes = crate::theme::file::themes_dir(file);
    let named = loaded
        .into_iter()
        .flat_map(|l| &l.theme_files)
        .filter_map(|f| f.parent().map(Path::to_owned));
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in themes.into_iter().chain(named) {
        if let Ok(dir) = fs::canonicalize(&dir)
            && dir.is_dir()
            && !dirs.contains(&dir)
        {
            dirs.push(dir);
        }
    }
    dirs
}

/// What tells a directory from another one put in its place under the
/// same path.
type DirId = (u64, u64);

fn dir_id(dir: &Path) -> Option<DirId> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(dir).ok().map(|m| (m.dev(), m.ino()))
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
            Harness::watch_with(dir, path, |_| {})
        }

        /// [`Harness::watch`], calling `hook` with each update on the
        /// watcher thread before passing it on.
        fn watch_with(
            dir: tempfile::TempDir,
            path: PathBuf,
            hook: impl FnMut(&ConfigUpdate) + Send + 'static,
        ) -> Harness {
            Harness::start(dir, path, || {}, hook)
        }

        /// [`Harness::watch`], the watcher thread running `first` before
        /// it does anything else, as if it started late.
        fn watch_late(
            dir: tempfile::TempDir,
            path: PathBuf,
            first: impl FnOnce() + Send + 'static,
        ) -> Harness {
            Harness::start(dir, path, first, |_| {})
        }

        fn start(
            dir: tempfile::TempDir,
            path: PathBuf,
            first: impl FnOnce() + Send + 'static,
            mut hook: impl FnMut(&ConfigUpdate) + Send + 'static,
        ) -> Harness {
            let (tx, updates) = mpsc::channel();
            let on_change = move |update| {
                hook(&update);
                let _ = tx.send(update);
            };
            let watcher =
                ConfigWatcher::spawn_after(path.clone(), Platform::Linux, first, on_change)
                    .unwrap();
            // No settling: the watches and the baseline are in place when
            // `spawn` returns, so the test's first write is a change.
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

    /// A kitty theme file with this background.
    fn kitty_theme(background: &str) -> String {
        let mut text = format!("foreground #ffffff\nbackground {background}\n");
        for i in 0..16 {
            text.push_str(&format!("color{i} #808080\n"));
        }
        text
    }

    fn background(loaded: &LoadedConfig) -> String {
        loaded.config.colors.background.to_string()
    }

    #[test]
    fn theme_files_are_watched() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&themes).unwrap();
        fs::create_dir(&elsewhere).unwrap();
        fs::write(themes.join("Mine.conf"), kitty_theme("#101010")).unwrap();
        fs::write(elsewhere.join("other.conf"), kitty_theme("#303030")).unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "theme = \"mine\"\n").unwrap();
        let h = Harness::watch(dir, path);

        // An edit of the theme in themes/.
        fs::write(themes.join("Mine.conf"), kitty_theme("#111111")).unwrap();
        assert_eq!(background(&h.next()), "#111111");
        // Other files there change nothing.
        fs::write(themes.join("notes.txt"), "x").unwrap();
        h.quiet();

        // A theme file elsewhere, by path: watched once the config names it.
        let other = elsewhere.join("other.conf");
        fs::write(&h.path, format!("theme = \"{}\"\n", other.display())).unwrap();
        assert_eq!(background(&h.next()), "#303030");
        fs::write(&other, kitty_theme("#313131")).unwrap();
        assert_eq!(background(&h.next()), "#313131");

        // A theme named before its file exists.
        fs::write(&h.path, "theme = \"later\"\n").unwrap();
        assert!(h.next().has_errors());
        fs::write(themes.join("later.conf"), kitty_theme("#404040")).unwrap();
        let loaded = h.next();
        assert!(!loaded.has_errors());
        assert_eq!(background(&loaded), "#404040");
    }

    #[test]
    fn a_theme_edited_before_its_directory_is_watched_is_reloaded() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        let other = elsewhere.join("other.conf");
        fs::write(&other, kitty_theme("#303030")).unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "").unwrap();
        // The callback runs after the config naming the theme was read
        // and before the theme's directory is watched: an edit made there
        // has no event, whatever the timing.
        let edit = other.clone();
        let h = Harness::watch_with(dir, path, move |update| {
            if update.as_ref().is_ok_and(|l| background(l) == "#303030") {
                fs::write(&edit, kitty_theme("#313131")).unwrap();
            }
        });
        fs::write(&h.path, format!("theme = \"{}\"\n", other.display())).unwrap();
        assert_eq!(background(&h.next()), "#303030");
        assert_eq!(background(&h.next()), "#313131");
        h.quiet();
    }

    #[test]
    fn a_theme_edited_before_the_watcher_thread_runs_is_delivered() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        let other = elsewhere.join("other.conf");
        fs::write(&other, kitty_theme("#303030")).unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, format!("theme = \"{}\"\n", other.display())).unwrap();
        // The thread starts late: the theme is edited after `spawn`
        // returned (the caller's own load may have read the old one) and
        // before the thread does anything. The baseline, and the watch on
        // the theme's directory, must already be in place.
        let edit = other.clone();
        let h = Harness::watch_late(dir, path, move || {
            fs::write(&edit, kitty_theme("#313131")).unwrap();
        });
        assert_eq!(background(&h.next()), "#313131");
        h.quiet();
    }

    #[test]
    fn a_themes_directory_moved_in_whole_is_read() {
        let dir = tempfile::tempdir().unwrap();
        // Made in a directory that is not watched, then moved next to the
        // config in one rename: the theme file in it has no event.
        let staging = dir.path().join("staging");
        fs::create_dir_all(staging.join("themes")).unwrap();
        fs::write(staging.join("themes/Mine.conf"), kitty_theme("#505050")).unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "theme = \"mine\"\n").unwrap();
        let h = Harness::watch(dir, path);
        fs::rename(staging.join("themes"), h.dir.path().join("themes")).unwrap();
        let loaded = h.next();
        assert!(!loaded.has_errors(), "{:?}", loaded.diagnostics);
        assert_eq!(background(&loaded), "#505050");
        h.quiet();
    }

    #[test]
    fn a_themes_directory_swapped_for_another_is_read_and_watched() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("Mine.conf"), kitty_theme("#101010")).unwrap();
        // The replacement, made in a directory that is not watched.
        let staging = dir.path().join("staging");
        fs::create_dir_all(staging.join("themes")).unwrap();
        fs::write(staging.join("themes/Mine.conf"), kitty_theme("#606060")).unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "theme = \"mine\"\n").unwrap();
        let h = Harness::watch(dir, path);
        // Swapped in two renames: the theme in the new directory has no
        // event, and (inotify) the watch on `themes/` follows the old one.
        fs::rename(&themes, h.dir.path().join("themes.old")).unwrap();
        fs::rename(staging.join("themes"), &themes).unwrap();
        assert_eq!(background(&h.next()), "#606060");
        // The new directory is the one watched from now on.
        fs::write(themes.join("Mine.conf"), kitty_theme("#616161")).unwrap();
        assert_eq!(background(&h.next()), "#616161");
        h.quiet();
    }

    #[test]
    fn a_themes_directory_deleted_and_made_again_is_watched() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("Mine.conf"), kitty_theme("#101010")).unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "theme = \"mine\"\n").unwrap();
        // Replaced as a dotfile sync does (`rm -r themes; cp -r … themes`)
        // before the thread looks, so all in one debounce. On Linux the new
        // directory often gets the old one's inode number back, while the
        // inotify watch went with the old one. (Only then does this show
        // the watch lost; `a_watch_the_backend_dropped_is_added_again`
        // stands for it every time.)
        let replaced = themes.clone();
        let h = Harness::watch_late(dir, path, move || {
            fs::remove_dir_all(&replaced).unwrap();
            fs::create_dir(&replaced).unwrap();
            fs::write(replaced.join("Mine.conf"), kitty_theme("#707070")).unwrap();
        });
        assert_eq!(background(&h.next()), "#707070");
        // The new directory is the one watched from now on.
        fs::write(themes.join("Mine.conf"), kitty_theme("#717171")).unwrap();
        assert_eq!(background(&h.next()), "#717171");
        h.quiet();
    }

    #[test]
    fn the_config_directory_deleted_and_made_again_is_watched() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("meltty");
        fs::create_dir(&config).unwrap();
        let path = config.join("meltty.toml");
        fs::write(&path, "[font]\nsize = 12\n").unwrap();
        // As above, with the only watched directory: nothing else would
        // ever tell the watcher again.
        let h = Harness::watch_late(dir, path, move || {
            fs::remove_dir_all(&config).unwrap();
            fs::create_dir(&config).unwrap();
            fs::write(config.join("meltty.toml"), "[font]\nsize = 15\n").unwrap();
        });
        assert_eq!(size(&h.next()), 15.0);
        fs::write(&h.path, "[font]\nsize = 16\n").unwrap();
        assert_eq!(size(&h.next()), 16.0);
        h.quiet();
    }

    #[test]
    fn a_watch_the_backend_dropped_is_added_again() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "").unwrap();
        let mut watcher = RecommendedWatcher::new(|_| {}, notify::Config::default()).unwrap();
        let mut state = State {
            last: Snapshot::read(&path),
            path,
            platform: Platform::Linux,
            watched: Vec::new(),
            loaded: None,
            theme_dirs: Vec::new(),
        };
        state.prime();
        assert!(state.rearm(&mut watcher));
        // Whether the directory under the watched path is still the one
        // watched cannot always be told from it (a new one can get the
        // old one's inode number), but the backend knows when it dropped
        // the watch. Here it is dropped behind the watcher's back.
        let themes = fs::canonicalize(themes).unwrap();
        watcher.unwatch(&themes).unwrap();
        assert!(state.rearm(&mut watcher), "the dropped watch was not added");
        let watched = watcher.watched_paths().unwrap();
        assert!(watched.iter().any(|w| w.path == themes), "{watched:?}");
        assert!(!state.rearm(&mut watcher));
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
