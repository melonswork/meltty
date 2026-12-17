//! Session restoration: the windows (frame, tabs with their names, split
//! layout, focus) and each pane's working directory, name and colour are
//! saved to a state file, and a launch without `-e`/`-d` opens them again with
//! fresh shells in the saved directories (`window.restore_session`).
//!
//! Only the layout and directories are saved: never scrollback, command
//! lines or what programs ran, and nothing is run again. The file is
//! untrusted input when read back (it may be corrupt or written by
//! someone else): its size, the number of windows, tabs and panes, ratios,
//! names and paths are all checked, and a file that does not parse or is
//! not a regular file is ignored.
//!
//! The file is `session.json` in the state directory
//! (`~/Library/Application Support/meltty` on macOS,
//! `$XDG_STATE_HOME/meltty` on Linux), or [`SESSION_FILE_ENV`]. A config
//! file other than the default one (`--config`, a "profile") has a
//! session of its own there (see [`session_path`]).
//!
//! One meltty process has the session at a time: the first to lock
//! `session.json.lock` next to it (see [`SessionFile::claim`]). Others
//! started while it runs (a launcher on Linux, `open -n` on macOS) neither
//! restore it, which would open that process's windows a second time, nor
//! save over it.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use meltty_mux::{Axis, SplitTree, Tab, TabId};
use meltty_term::Rgb;
use serde::{Deserialize, Serialize};

use crate::layout::Mux;
use crate::pane::{PaneId, PaneLaunch};
use crate::platform;
use crate::state_file::{create_private_dir, open_regular, write_file};

/// Environment variable naming the session file instead of the default
/// one (tests and scripted runs).
pub const SESSION_FILE_ENV: &str = "MELTTY_SESSION_FILE";

/// The file format's version; files of other versions are ignored.
const VERSION: u32 = 1;
/// Largest session file read, in bytes.
pub const MAX_FILE_BYTES: u64 = 1 << 20;
/// Windows restored at most.
pub const MAX_WINDOWS: usize = 32;
/// Tabs restored per window at most.
pub const MAX_TABS: usize = 64;
/// Panes per tab at most: a tab with more is neither saved nor
/// restored. Also keeps the file's nesting well within what the JSON
/// parser accepts (128 levels; a split takes two).
pub const MAX_PANES: usize = 32;
/// Panes in all at most: each starts a login shell and takes a
/// pseudo-terminal, of which a system has a few hundred (`kern.tty.ptmx_max`
/// is 511 on macOS). Tabs past this are neither saved nor restored.
pub const MAX_TOTAL_PANES: usize = 128;
/// Longest tab name kept, in characters.
const MAX_NAME: usize = 256;
/// Longest directory kept, in bytes.
const MAX_PATH: usize = 4096;
/// Window sizes outside this range (logical points) are not restored.
const SIZE_RANGE: std::ops::RangeInclusive<f64> = 50.0..=100_000.0;
/// Window positions further out than this (physical pixels) are not
/// restored.
const MAX_POSITION: i32 = 1_000_000;

/// How long after a change the session is saved (changes come in bursts:
/// a window being dragged, several splits).
const SAVE_DELAY: Duration = Duration::from_secs(1);
/// How often the session is saved anyway (directories change without a
/// layout change).
const SAVE_PERIOD: Duration = Duration::from_secs(30);

/// The saved windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// The file format's version.
    pub version: u32,
    /// The windows, the active one first.
    pub windows: Vec<WindowState>,
}

/// A saved window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    /// Where it was and how big.
    #[serde(default)]
    pub frame: Frame,
    /// Its tabs, in tab bar order.
    pub tabs: Vec<TabState>,
    /// The index of the active tab.
    #[serde(default)]
    pub active_tab: usize,
}

/// A window's place on the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Frame {
    /// The top-left corner of the window (with its title bar), physical
    /// pixels on the desktop; `None` where windows cannot tell (Wayland).
    #[serde(default)]
    pub position: Option<(i32, i32)>,
    /// The size of the window's content, logical points.
    #[serde(default)]
    pub size: Option<(f64, f64)>,
    /// The window was maximized.
    #[serde(default)]
    pub maximized: bool,
    /// The window was fullscreen.
    #[serde(default)]
    pub fullscreen: bool,
}

/// A saved tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    /// The name given with `rename_tab`.
    #[serde(default)]
    pub name: Option<String>,
    /// Its panes and splits.
    pub layout: Layout,
    /// The focused pane, by its index in tree order.
    #[serde(default)]
    pub focused: usize,
}

/// A saved split tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// A pane, with its working directory.
    Pane {
        /// Absolute, as text (a directory that is not UTF-8 is not saved).
        #[serde(default)]
        cwd: Option<String>,
        /// The name given with `rename_pane`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Its colour (`pane_color`, OSC 6), `#rrggbb`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    /// Two parts side by side or stacked.
    Split {
        /// `"horizontal"`: side by side; `"vertical"`: stacked.
        axis: SavedAxis,
        /// The first part's share, 0 to 1 (anything else, `null`
        /// included, is an even split).
        #[serde(default = "even", deserialize_with = "lenient_ratio")]
        ratio: f64,
        /// Left or top part.
        first: Box<Layout>,
        /// Right or bottom part.
        second: Box<Layout>,
    },
}

fn even() -> f64 {
    0.5
}

/// A ratio, `null` (how NaN is written) being an even split.
fn lenient_ratio<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(0.5))
}

/// [`Axis`] in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedAxis {
    /// Side by side.
    Horizontal,
    /// Stacked.
    Vertical,
}

impl From<Axis> for SavedAxis {
    fn from(axis: Axis) -> SavedAxis {
        match axis {
            Axis::Horizontal => SavedAxis::Horizontal,
            Axis::Vertical => SavedAxis::Vertical,
        }
    }
}

impl From<SavedAxis> for Axis {
    fn from(axis: SavedAxis) -> Axis {
        match axis {
            SavedAxis::Horizontal => Axis::Horizontal,
            SavedAxis::Vertical => Axis::Vertical,
        }
    }
}

impl Session {
    /// A session of `windows`, within the limits a session file is
    /// restored with (see [`Session::sanitize`]).
    pub fn new(windows: Vec<WindowState>) -> Session {
        let mut session = Session {
            version: VERSION,
            windows,
        };
        session.limit();
        session
    }

    /// At most [`MAX_WINDOWS`] windows with tabs, [`MAX_TABS`] tabs per
    /// window, tabs of at most [`MAX_PANES`] panes, and [`MAX_TOTAL_PANES`]
    /// panes in all: the tabs from the first that would go past it on are
    /// dropped.
    fn limit(&mut self) {
        self.windows.truncate(MAX_WINDOWS);
        let mut left = MAX_TOTAL_PANES;
        for window in &mut self.windows {
            window.tabs.truncate(MAX_TABS);
            window.tabs.retain(|tab| {
                let panes = tab.layout.pane_count();
                if panes > MAX_PANES {
                    return false;
                }
                if panes > left {
                    left = 0;
                    return false;
                }
                left -= panes;
                true
            });
        }
        self.windows.retain(|window| !window.tabs.is_empty());
    }

    /// Parse and check a session file's text. Errors only when it is not
    /// a session at all; parts that are too big or odd are dropped or
    /// fixed (see [`Session::sanitize`]).
    pub fn parse(text: &[u8]) -> Result<Session, String> {
        let session: Session = serde_json::from_slice(text).map_err(|e| e.to_string())?;
        if session.version != VERSION {
            return Err(format!("unknown version {}", session.version));
        }
        Ok(session.sanitize())
    }

    /// Keep what can be restored: at most [`MAX_WINDOWS`] windows with
    /// tabs, [`MAX_TABS`] tabs per window, tabs of at most [`MAX_PANES`]
    /// panes, [`MAX_TOTAL_PANES`] panes in all; ratios within 0–1, indexes in range, names without control
    /// characters, sizes and positions in sane ranges, and only working
    /// directories that are absolute and exist.
    pub fn sanitize(mut self) -> Session {
        self.limit();
        for window in &mut self.windows {
            for tab in &mut window.tabs {
                tab.layout.sanitize();
                tab.name = tab.name.take().and_then(|name| clean_name(&name));
                tab.focused = tab.focused.min(tab.layout.pane_count() - 1);
            }
            window.active_tab = window.active_tab.min(window.tabs.len().saturating_sub(1));
            window.frame.sanitize();
        }
        self
    }

    /// The session as the file's text.
    pub fn to_json(&self) -> String {
        // Plain data: serializing cannot fail.
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

impl Frame {
    fn sanitize(&mut self) {
        let ok = |(w, h): (f64, f64)| SIZE_RANGE.contains(&w) && SIZE_RANGE.contains(&h);
        self.size = self.size.filter(|&size| ok(size));
        let near = |v: i32| v.checked_abs().is_some_and(|v| v <= MAX_POSITION);
        self.position = self.position.filter(|&(x, y)| near(x) && near(y));
    }
}

/// `tree` without the panes `keep` turns down: a split left with one
/// part is that part; `None` when no pane is left.
pub fn prune<P>(tree: SplitTree<P>, keep: &mut dyn FnMut(&P) -> bool) -> Option<SplitTree<P>> {
    match tree {
        SplitTree::Pane(pane) => keep(&pane).then_some(SplitTree::Pane(pane)),
        SplitTree::Split {
            axis,
            ratio,
            first,
            second,
        } => match (prune(*first, keep), prune(*second, keep)) {
            (Some(first), Some(second)) => Some(SplitTree::split(axis, ratio, first, second)),
            (one, None) | (None, one) => one,
        },
    }
}

/// What the session keeps of a pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedPane {
    /// Its shell's working directory.
    pub cwd: Option<PathBuf>,
    /// The name given with `rename_pane`.
    pub name: Option<String>,
    /// Its colour (`pane_color`, OSC 6).
    pub color: Option<Rgb>,
}

impl Layout {
    /// The layout of a tab's `tree`, each pane as `saved` says.
    pub fn from_tree<P>(tree: SplitTree<P>, saved: &mut dyn FnMut(P) -> SavedPane) -> Layout {
        match tree {
            SplitTree::Pane(pane) => {
                let SavedPane { cwd, name, color } = saved(pane);
                Layout::Pane {
                    cwd: cwd
                        .filter(|dir| dir.is_absolute())
                        .and_then(|dir| dir.to_str().map(str::to_owned)),
                    name,
                    color: color.map(|c| format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)),
                }
            }
            SplitTree::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let first = Layout::from_tree(*first, saved);
                Layout::Split {
                    axis: axis.into(),
                    ratio,
                    first: Box::new(first),
                    second: Box::new(Layout::from_tree(*second, saved)),
                }
            }
        }
    }

    /// The split tree to rebuild, with what was saved of each pane.
    pub fn to_tree(&self) -> SplitTree<SavedPane> {
        match self {
            Layout::Pane { cwd, name, color } => SplitTree::Pane(SavedPane {
                cwd: cwd.as_ref().map(PathBuf::from),
                name: name.clone(),
                color: color.as_deref().and_then(parse_color),
            }),
            Layout::Split {
                axis,
                ratio,
                first,
                second,
            } => SplitTree::split((*axis).into(), *ratio, first.to_tree(), second.to_tree()),
        }
    }

    /// Number of panes.
    pub fn pane_count(&self) -> usize {
        match self {
            Layout::Pane { .. } => 1,
            Layout::Split { first, second, .. } => {
                first.pane_count().saturating_add(second.pane_count())
            }
        }
    }

    fn sanitize(&mut self) {
        match self {
            Layout::Pane { cwd, name, color } => {
                *cwd = cwd.take().filter(|dir| usable_dir(dir));
                *name = name.take().and_then(|name| clean_name(&name));
                *color = color.take().filter(|c| parse_color(c).is_some());
            }
            Layout::Split {
                ratio,
                first,
                second,
                ..
            } => {
                *ratio = if ratio.is_finite() {
                    ratio.clamp(0.0, 1.0)
                } else {
                    0.5
                };
                first.sanitize();
                second.sanitize();
            }
        }
    }
}

/// Whether a saved working directory can be started in: an absolute path
/// of an existing directory, of sane length, without NUL.
fn usable_dir(dir: &str) -> bool {
    dir.len() <= MAX_PATH
        && !dir.contains('\0')
        && Path::new(dir).is_absolute()
        && Path::new(dir).is_dir()
}

/// A saved colour: `#rrggbb` (or any form the config file takes).
fn parse_color(text: &str) -> Option<Rgb> {
    let c = text.parse::<meltty_config::Rgb>().ok()?;
    Some(Rgb::new(c.r, c.g, c.b))
}

/// A tab or pane name as shown: no control characters, at most
/// [`MAX_NAME`] characters, `None` if blank.
fn clean_name(name: &str) -> Option<String> {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// A window to open: its tabs and splits, what to start in each pane,
/// the names of its tabs and where it goes.
#[derive(Debug)]
pub struct WindowSetup {
    /// The tabs and splits, with fresh pane ids.
    pub mux: Mux,
    /// What each pane runs, in tab and tree order.
    pub launches: Vec<(PaneId, PaneLaunch)>,
    /// Names given to tabs.
    pub names: Vec<(TabId, String)>,
    /// Names given to panes.
    pub pane_names: Vec<(PaneId, String)>,
    /// Colours given to panes.
    pub pane_colors: Vec<(PaneId, Rgb)>,
    /// Where the window goes (`None`: where new windows go).
    pub frame: Option<Frame>,
}

impl WindowSetup {
    /// A new window with one pane running `launch`.
    pub fn new(launch: PaneLaunch) -> WindowSetup {
        let pane = PaneId::next();
        WindowSetup {
            mux: Mux::new(Tab::new(pane)),
            launches: vec![(pane, launch)],
            names: Vec::new(),
            pane_names: Vec::new(),
            pane_colors: Vec::new(),
            frame: None,
        }
    }

    /// A window for the running pane `pane`, moved out of another one
    /// ([`TermWindow::take_pane`]): nothing to start, at `frame` (`None`:
    /// where new windows go).
    ///
    /// [`TermWindow::take_pane`]: crate::window::TermWindow::take_pane
    pub fn for_pane(pane: PaneId, frame: Option<Frame>) -> WindowSetup {
        WindowSetup {
            mux: Mux::new(Tab::new(pane)),
            launches: Vec::new(),
            names: Vec::new(),
            pane_names: Vec::new(),
            pane_colors: Vec::new(),
            frame,
        }
    }

    /// A window for the running panes of `tab`, moved out of another
    /// window with its splits, focus and `name` ([`TermWindow::take_tab`]):
    /// nothing to start, where new windows go.
    ///
    /// [`TermWindow::take_tab`]: crate::window::TermWindow::take_tab
    pub fn for_tab(tab: Tab<PaneId>, name: Option<String>) -> WindowSetup {
        let names = name.map(|name| vec![(tab.id(), name)]).unwrap_or_default();
        WindowSetup {
            mux: Mux::new(tab),
            launches: Vec::new(),
            names,
            pane_names: Vec::new(),
            pane_colors: Vec::new(),
            frame: None,
        }
    }

    /// A saved window again: its tabs with their splits, names and focus,
    /// a fresh shell in each pane in its saved directory (the configured
    /// one when it was not saved), with its saved name and colour. `None`
    /// if it has no tabs.
    pub fn restore(state: &WindowState) -> Option<WindowSetup> {
        let mut mux: Option<Mux> = None;
        let mut launches = Vec::new();
        let mut names = Vec::new();
        let mut pane_names = Vec::new();
        let mut pane_colors = Vec::new();
        for saved in &state.tabs {
            let tree = saved.layout.to_tree().map(&mut |saved: SavedPane| {
                let pane = PaneId::next();
                let cwd = saved.cwd;
                launches.push((pane, PaneLaunch { command: None, cwd }));
                if let Some(name) = saved.name {
                    pane_names.push((pane, name));
                }
                if let Some(color) = saved.color {
                    pane_colors.push((pane, color));
                }
                pane
            });
            let panes: Vec<PaneId> = tree.panes().into_iter().copied().collect();
            let focused = panes.get(saved.focused).or(panes.first()).copied();
            let Some(tab) = focused.and_then(|f| Tab::from_split_tree(tree, f).ok()) else {
                continue; // Invariant: fresh ids are unique.
            };
            if let Some(name) = &saved.name {
                names.push((tab.id(), name.clone()));
            }
            match &mut mux {
                None => mux = Some(Mux::new(tab)),
                Some(mux) => {
                    let _ = mux.add_tab(tab);
                }
            }
        }
        let mut mux = mux?;
        let _ = mux.select(state.active_tab.min(mux.len() - 1));
        Some(WindowSetup {
            mux,
            launches,
            names,
            pane_names,
            pane_colors,
            frame: Some(state.frame),
        })
    }
}

/// Where the session of meltty with the config file `config` is saved:
/// [`SESSION_FILE_ENV`], else in the state directory the file
/// [`session_file_name`] gives. `None` without a home directory.
pub fn session_path(config: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(SESSION_FILE_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let default = meltty_config::default_config_path();
    Some(platform::state_dir()?.join(session_file_name(config, default.as_deref())))
}

/// The name of the session file for the config file `config`, `default`
/// being the default one: `session.json` for that, and for another
/// (`--config work.toml`) `session-work-HASH.json`, HASH from its path,
/// so that each config file restores the windows it had and a config
/// tried out once never saves its window over the usual ones.
pub fn session_file_name(config: Option<&Path>, default: Option<&Path>) -> String {
    let Some(config) = config.map(crate::config::resolved) else {
        return "session.json".into();
    };
    if default.map(crate::config::resolved).as_ref() == Some(&config) {
        return "session.json".into();
    }
    let stem = config
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let stem: String = stem
        .chars()
        .take(32)
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
            _ => '_',
        })
        .collect();
    format!("session-{stem}-{:08x}.json", fnv1a(config.as_os_str()))
}

/// The 32-bit FNV-1a hash of `text`'s bytes: stable across Rust releases
/// and runs, unlike the standard library's hasher.
fn fnv1a(text: &std::ffi::OsStr) -> u32 {
    text.as_encoded_bytes()
        .iter()
        .fold(0x811c_9dc5, |hash, &b| {
            (hash ^ u32::from(b)).wrapping_mul(0x0100_0193)
        })
}

/// Read the session saved at `path`. `None` if there is none, or it is
/// not a regular file, too big or not a session (logged).
pub fn load(path: &Path) -> Option<Session> {
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("session: cannot read {}: {e}", path.display());
            return None;
        }
    };
    let mut text = Vec::new();
    if let Err(e) = file.take(MAX_FILE_BYTES + 1).read_to_end(&mut text) {
        log::warn!("session: cannot read {}: {e}", path.display());
        return None;
    }
    if text.len() as u64 > MAX_FILE_BYTES {
        log::warn!(
            "session: {} is larger than {MAX_FILE_BYTES} bytes; not restored",
            path.display()
        );
        return None;
    }
    match Session::parse(&text) {
        Ok(session) => Some(session),
        Err(e) => {
            log::warn!("session: {} is not restored: {e}", path.display());
            None
        }
    }
}

/// Open the lock file at `path` (made readable by the user only) and
/// lock it, without waiting for another process that has it.
fn lock(path: &Path) -> Result<fs::File, fs::TryLockError> {
    use fs::TryLockError::Error;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        create_private_dir(dir).map_err(Error)?;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Never wait on a FIFO put there.
        options.mode(0o600).custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(Error)?;
    if !file.metadata().map_err(Error)?.is_file() {
        return Err(Error(io::Error::other("not a regular file")));
    }
    file.try_lock()?;
    Ok(file)
}

/// The session file while meltty runs: when to save, and what was saved
/// last (an unchanged session is not written again).
#[derive(Debug)]
pub struct SessionFile {
    path: PathBuf,
    /// Locked while this process has the session (see
    /// [`SessionFile::claim`]); unlocked when it is closed, as the process
    /// ends.
    _lock: fs::File,
    last: Option<String>,
    /// A change to save, by then.
    due: Option<Instant>,
    /// The next save in any case.
    next_periodic: Instant,
}

impl SessionFile {
    /// The session file at `path`, for this process to restore and save,
    /// unless another process has it: `None` while another meltty process
    /// holds the lock on `path` with `.lock` added, or when it cannot be
    /// locked (logged).
    pub fn claim(path: PathBuf, now: Instant) -> Option<SessionFile> {
        let mut lock_path = path.as_os_str().to_owned();
        lock_path.push(".lock");
        let lock_path = PathBuf::from(lock_path);
        let lock = match lock(&lock_path) {
            Ok(lock) => lock,
            Err(fs::TryLockError::WouldBlock) => {
                log::info!(
                    "session: another meltty process restores and saves {}; \
                     this one leaves it alone",
                    path.display()
                );
                return None;
            }
            Err(fs::TryLockError::Error(e)) => {
                log::warn!(
                    "session: cannot lock {}, so it is neither restored nor saved: {e}",
                    lock_path.display()
                );
                return None;
            }
        };
        Some(SessionFile {
            path,
            _lock: lock,
            last: None,
            due: None,
            next_periodic: now + SAVE_PERIOD,
        })
    }

    /// Where it is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The windows changed at `now`: save soon.
    pub fn changed(&mut self, now: Instant) {
        self.due.get_or_insert(now + SAVE_DELAY);
    }

    /// When to save next.
    pub fn deadline(&self) -> Instant {
        self.due
            .map_or(self.next_periodic, |due| due.min(self.next_periodic))
    }

    /// Whether it is time to save.
    pub fn is_due(&self, now: Instant) -> bool {
        self.deadline() <= now
    }

    /// Save `session` now (if it differs from what was saved last).
    pub fn save(&mut self, session: &Session, now: Instant) {
        self.due = None;
        self.next_periodic = now + SAVE_PERIOD;
        let text = session.to_json();
        if self.last.as_ref() == Some(&text) {
            return;
        }
        match write_file(&self.path, &text) {
            Ok(()) => {
                log::debug!(
                    "session: saved {} windows to {}",
                    session.windows.len(),
                    self.path.display()
                );
                self.last = Some(text);
            }
            Err(e) => log::warn!("session: cannot write {}: {e}", self.path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("meltty-session-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pane(cwd: Option<&Path>) -> Layout {
        Layout::Pane {
            cwd: cwd.map(|p| p.to_str().unwrap().to_owned()),
            name: None,
            color: None,
        }
    }

    fn named(cwd: Option<&Path>, name: &str) -> Layout {
        Layout::Pane {
            cwd: cwd.map(|p| p.to_str().unwrap().to_owned()),
            name: Some(name.into()),
            color: Some("#c80003".into()),
        }
    }

    fn split(axis: SavedAxis, ratio: f64, first: Layout, second: Layout) -> Layout {
        Layout::Split {
            axis,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn sample(dir: &Path) -> Session {
        Session::new(vec![WindowState {
            frame: Frame {
                position: Some((120, -40)),
                size: Some((900.0, 600.5)),
                maximized: false,
                fullscreen: false,
            },
            tabs: vec![
                TabState {
                    name: Some("build".into()),
                    layout: split(
                        SavedAxis::Horizontal,
                        0.3,
                        pane(Some(dir)),
                        split(
                            SavedAxis::Vertical,
                            0.5,
                            named(None, "logs"),
                            pane(Some(dir)),
                        ),
                    ),
                    focused: 2,
                },
                TabState {
                    name: None,
                    layout: pane(None),
                    focused: 0,
                },
            ],
            active_tab: 1,
        }])
    }

    #[test]
    fn a_session_survives_saving_and_loading() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("state/meltty/session.json");
        let session = sample(&dir);
        let now = Instant::now();
        let mut file = SessionFile::claim(path.clone(), now).unwrap();
        file.save(&session, now);
        assert_eq!(load(&path), Some(session.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(!dir.join("state/meltty/session.json.tmp").exists());
        // The text names what is saved, nothing else.
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"build\"") && text.contains("\"horizontal\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn layouts_convert_to_split_trees_and_back() {
        let dir = temp_dir("tree");
        let layout = sample(&dir).windows[0].tabs[0].layout.clone();
        let tree = layout.to_tree();
        assert_eq!(tree.panes().len(), 3);
        assert_eq!(tree.panes()[0].cwd, Some(dir.clone()));
        assert_eq!(tree.panes()[1].cwd, None);
        assert_eq!(tree.panes()[1].name.as_deref(), Some("logs"));
        assert_eq!(tree.panes()[1].color, Some(Rgb::new(0xc8, 0, 3)));
        let back = Layout::from_tree(tree, &mut |saved| saved);
        assert_eq!(back, layout);
        // Relative directories are not saved.
        let relative = Layout::from_tree(SplitTree::Pane(()), &mut |()| SavedPane {
            cwd: Some("src".into()),
            ..SavedPane::default()
        });
        assert_eq!(relative, pane(None));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pruned_trees_close_up_around_the_panes_left_out() {
        use meltty_mux::Axis;
        let tree = SplitTree::split(
            Axis::Horizontal,
            0.3,
            SplitTree::Pane(1),
            SplitTree::split(Axis::Vertical, 0.6, SplitTree::Pane(2), SplitTree::Pane(3)),
        );
        let without = |out: &[i32]| prune(tree.clone(), &mut |p| !out.contains(p));
        assert_eq!(without(&[]), Some(tree.clone()));
        assert_eq!(
            without(&[2]),
            Some(SplitTree::split(
                Axis::Horizontal,
                0.3,
                SplitTree::Pane(1),
                SplitTree::Pane(3)
            ))
        );
        assert_eq!(
            without(&[1]),
            Some(SplitTree::split(
                Axis::Vertical,
                0.6,
                SplitTree::Pane(2),
                SplitTree::Pane(3)
            ))
        );
        assert_eq!(without(&[1, 3]), Some(SplitTree::Pane(2)));
        assert_eq!(without(&[1, 2, 3]), None);
    }

    #[test]
    fn missing_unreadable_and_foreign_files_restore_nothing() {
        let dir = temp_dir("bad");
        assert_eq!(load(&dir.join("none.json")), None);
        let path = dir.join("session.json");
        for text in [
            "",
            "not json",
            "{\"version\": 1}",
            "{\"version\": 99, \"windows\": []}",
            "{\"version\": 1, \"windows\": [{\"tabs\": [{\"layout\": {\"pane\": 5}}]}]}",
            "[1, 2, 3]",
        ] {
            fs::write(&path, text).unwrap();
            assert_eq!(load(&path), None, "{text}");
        }
        // Too big.
        let big = format!(
            "{{\"version\": 1, \"windows\": [], \"pad\": \"{}\"}}",
            "x".repeat(MAX_FILE_BYTES as usize)
        );
        fs::write(&path, big).unwrap();
        assert_eq!(load(&path), None);
        // Nested deeper than the parser allows: an error, not a crash.
        let deep = format!(
            "{{\"version\": 1, \"windows\": [{{\"tabs\": [{{\"layout\": {}{}}}]}}]}}",
            "{\"split\": {\"axis\": \"vertical\", \"ratio\": 0.5, \"second\": {\"pane\": {}}, \"first\": "
                .repeat(10_000),
            "{\"pane\": {}}".to_owned() + &"}}".repeat(10_000)
        );
        fs::write(&path, deep).unwrap();
        assert_eq!(load(&path), None);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Make a FIFO at `path`.
    fn mkfifo(path: &Path) {
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn fifos_and_directories_are_not_read_or_written_through() {
        let dir = temp_dir("fifo");
        // Opening a FIFO for reading would wait for a writer: the test
        // would hang.
        let fifo = dir.join("fifo.json");
        mkfifo(&fifo);
        assert_eq!(load(&fifo), None);
        assert_eq!(load(&dir), None);
        assert_eq!(load(Path::new("/dev/zero")), None);
        // Nor does a FIFO in place of the temporary file stop saving.
        let path = dir.join("session.json");
        mkfifo(&dir.join("session.json.tmp"));
        let session = sample(&dir);
        let now = Instant::now();
        SessionFile::claim(path.clone(), now)
            .unwrap()
            .save(&session, now);
        assert_eq!(load(&path), Some(session));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hostile_values_are_dropped_or_tamed() {
        let dir = temp_dir("hostile");
        let file = dir.join("a-file");
        fs::write(&file, "").unwrap();
        let mut session = sample(&dir);
        let window = &mut session.windows[0];
        window.frame.size = Some((1e12, 5.0));
        window.frame.position = Some((i32::MIN, 3));
        window.active_tab = 99;
        window.tabs[0].focused = 99;
        window.tabs[0].name = Some("\u{1b}]0;evil\u{7}  ".into());
        window.tabs[1].name = Some(format!("{}x", "n".repeat(MAX_NAME)));
        window.tabs[0].layout = split(
            SavedAxis::Horizontal,
            f64::NAN,
            Layout::Pane {
                cwd: Some("relative/dir".into()),
                name: Some("\u{1b}[2J  ".into()),
                color: Some("not a colour".into()),
            },
            split(
                SavedAxis::Vertical,
                -7.0,
                Layout::Pane {
                    cwd: Some(file.to_str().unwrap().into()),
                    name: Some(" \t ".into()),
                    color: Some("#00ff00".into()),
                },
                Layout::Pane {
                    cwd: Some("/no/such/dir\0".into()),
                    name: Some("n".repeat(MAX_NAME + 5)),
                    color: Some("#".repeat(10_000)),
                },
            ),
        );
        // A tab with too many panes, an empty window, too many windows.
        let mut big = pane(None);
        for _ in 0..MAX_PANES {
            big = split(SavedAxis::Vertical, 0.5, big, pane(None));
        }
        window.tabs.push(TabState {
            name: None,
            layout: big,
            focused: 0,
        });
        let empty = WindowState {
            frame: Frame::default(),
            tabs: Vec::new(),
            active_tab: 0,
        };
        session.windows.push(empty);
        let extra = session.windows[0].clone();
        session
            .windows
            .extend(std::iter::repeat_n(extra, MAX_WINDOWS + 5));
        let text = session.to_json();
        let loaded = Session::parse(text.as_bytes()).unwrap();
        assert_eq!(loaded.windows.len(), MAX_WINDOWS - 1);
        // What is saved is within the limits too.
        assert_eq!(
            Session::new(session.windows.clone()).windows.len(),
            MAX_WINDOWS - 1
        );
        let window = &loaded.windows[0];
        assert_eq!(window.frame.size, None);
        assert_eq!(window.frame.position, None);
        assert_eq!(window.tabs.len(), 2, "the tab with too many panes is gone");
        assert_eq!(window.active_tab, 1);
        let tab = &window.tabs[0];
        assert_eq!(tab.focused, 2);
        assert_eq!(tab.name.as_deref(), Some("]0;evil"));
        assert_eq!(
            window.tabs[1].name.as_ref().map(|n| n.chars().count()),
            Some(MAX_NAME)
        );
        let tree = tab.layout.to_tree();
        assert!(tree.panes().iter().all(|saved| saved.cwd.is_none()));
        let names: Vec<_> = tree.panes().iter().map(|p| p.name.clone()).collect();
        assert_eq!(
            names,
            [Some("[2J".to_owned()), None, Some("n".repeat(MAX_NAME))],
            "pane names are cleaned like tab names"
        );
        let colors: Vec<_> = tree.panes().iter().map(|p| p.color).collect();
        assert_eq!(colors, [None, Some(Rgb::new(0, 0xff, 0)), None]);
        let SplitTree::Split { ratio, second, .. } = tree else {
            panic!("a split");
        };
        assert_eq!(ratio, 0.5);
        let SplitTree::Split { ratio, .. } = *second else {
            panic!("a split");
        };
        assert_eq!(ratio, 0.0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_starts_a_bounded_number_of_shells() {
        // Every window full of one-pane tabs: 2048 shells unchecked.
        let window = WindowState {
            frame: Frame::default(),
            tabs: vec![
                TabState {
                    name: None,
                    layout: pane(None),
                    focused: 0,
                };
                MAX_TABS
            ],
            active_tab: MAX_TABS - 1,
        };
        let session = Session {
            version: VERSION,
            windows: vec![window; MAX_WINDOWS],
        };
        let text = session.to_json();
        assert!((text.len() as u64) < MAX_FILE_BYTES);
        let loaded = Session::parse(text.as_bytes()).unwrap();
        let panes: usize = loaded
            .windows
            .iter()
            .flat_map(|w| &w.tabs)
            .map(|t| t.layout.pane_count())
            .sum();
        assert_eq!(panes, MAX_TOTAL_PANES);
        assert_eq!(loaded.windows.len(), MAX_TOTAL_PANES / MAX_TABS);
        assert!(loaded.windows.iter().all(|w| w.active_tab < w.tabs.len()));
        // Once a tab does not fit, the smaller ones after it go too.
        let big = |panes: usize| {
            let mut layout = pane(None);
            for _ in 1..panes {
                layout = split(SavedAxis::Vertical, 0.5, layout, pane(None));
            }
            TabState {
                name: None,
                layout,
                focused: 0,
            }
        };
        let full = WindowState {
            frame: Frame::default(),
            tabs: vec![big(MAX_PANES); MAX_TOTAL_PANES / MAX_PANES - 1],
            active_tab: 0,
        };
        let last = WindowState {
            frame: Frame::default(),
            tabs: vec![big(MAX_PANES - 1), big(MAX_PANES), big(1)],
            active_tab: 0,
        };
        let session = Session::new(vec![full, last]);
        assert_eq!(session.windows[1].tabs.len(), 1);
        assert_eq!(
            session.windows[1].tabs[0].layout.pane_count(),
            MAX_PANES - 1
        );
    }

    #[test]
    fn a_window_for_a_moved_pane_starts_nothing() {
        let pane = PaneId::next();
        let frame = Frame {
            position: Some((40, 60)),
            ..Frame::default()
        };
        let setup = WindowSetup::for_pane(pane, Some(frame));
        assert_eq!(setup.mux.panes(), [pane]);
        assert!(setup.launches.is_empty());
        assert!(setup.names.is_empty());
        assert!(setup.pane_names.is_empty());
        assert!(setup.pane_colors.is_empty());
        assert_eq!(setup.frame, Some(frame));
    }

    #[test]
    fn a_window_for_a_moved_tab_keeps_its_splits_and_name() {
        let (a, b) = (PaneId::next(), PaneId::next());
        let mut tab = Tab::new(a);
        tab.split(a, meltty_mux::Direction::Right, b).unwrap();
        let id = tab.id();
        let setup = WindowSetup::for_tab(tab, Some("logs".into()));
        assert_eq!(setup.mux.panes(), [a, b]);
        assert_eq!(setup.mux.focused_pane(), b);
        assert_eq!(setup.names, [(id, "logs".to_owned())]);
        assert!(setup.launches.is_empty());
        assert_eq!(setup.frame, None);
        assert!(WindowSetup::for_tab(Tab::new(a), None).names.is_empty());
    }

    #[test]
    fn saved_windows_are_set_up_again() {
        let dir = temp_dir("setup");
        let session = sample(&dir);
        let setup = WindowSetup::restore(&session.windows[0]).unwrap();
        assert_eq!(setup.mux.len(), 2);
        assert_eq!(setup.mux.active(), 1);
        let first = setup.mux.tab(0).unwrap();
        let panes = first.panes();
        assert_eq!(panes.len(), 3);
        assert_eq!(first.focused(), panes[2]);
        assert_eq!(setup.names, [(first.id(), "build".to_owned())]);
        assert_eq!(setup.frame, Some(session.windows[0].frame));
        // Fresh shells, in the saved directories.
        let launches: Vec<_> = setup.launches.iter().map(|(id, l)| (*id, l)).collect();
        assert_eq!(launches.len(), 4);
        assert_eq!(launches[0].0, panes[0]);
        assert!(launches.iter().all(|(_, l)| l.command.is_none()));
        assert_eq!(launches[0].1.cwd.as_deref(), Some(dir.as_path()));
        assert_eq!(launches[1].1.cwd, None);
        assert_eq!(setup.pane_names, [(panes[1], "logs".to_owned())]);
        assert_eq!(setup.pane_colors, [(panes[1], Rgb::new(0xc8, 0, 3))]);
        // The tab rebuilt has the saved shape.
        let layout = Layout::from_tree(first.split_tree(), &mut |id| SavedPane {
            cwd: setup
                .launches
                .iter()
                .find(|(pane, _)| *pane == id)
                .and_then(|(_, l)| l.cwd.clone()),
            name: setup
                .pane_names
                .iter()
                .find(|(pane, _)| *pane == id)
                .map(|(_, name)| name.clone()),
            color: setup
                .pane_colors
                .iter()
                .find(|(pane, _)| *pane == id)
                .map(|(_, color)| *color),
        });
        assert_eq!(layout, session.windows[0].tabs[0].layout);
        // A window without tabs is nothing to open.
        let empty = WindowState {
            frame: Frame::default(),
            tabs: Vec::new(),
            active_tab: 0,
        };
        assert!(WindowSetup::restore(&empty).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_largest_tab_is_saved_and_restored() {
        // A chain of splits as deep as a tab can have.
        let mut layout = pane(None);
        for _ in 1..MAX_PANES {
            layout = split(SavedAxis::Horizontal, 0.5, pane(None), layout);
        }
        let tab = TabState {
            name: None,
            layout,
            focused: MAX_PANES - 1,
        };
        let session = Session::new(vec![WindowState {
            frame: Frame::default(),
            tabs: vec![tab],
            active_tab: 0,
        }]);
        assert_eq!(session.windows.len(), 1);
        let loaded = Session::parse(session.to_json().as_bytes()).unwrap();
        assert_eq!(loaded, session);
        let setup = WindowSetup::restore(&loaded.windows[0]).unwrap();
        assert_eq!(setup.mux.active_tab().len(), MAX_PANES);
    }

    #[test]
    fn saves_wait_for_changes_to_settle_and_skip_repeats() {
        let dir = temp_dir("timing");
        let path = dir.join("session.json");
        let now = Instant::now();
        let mut file = SessionFile::claim(path.clone(), now).unwrap();
        assert_eq!(file.deadline(), now + SAVE_PERIOD);
        file.changed(now);
        file.changed(now + Duration::from_millis(500));
        assert_eq!(file.deadline(), now + SAVE_DELAY);
        assert!(!file.is_due(now));
        assert!(file.is_due(now + SAVE_DELAY));
        let session = sample(&dir);
        file.save(&session, now + SAVE_DELAY);
        assert!(path.exists());
        assert_eq!(file.deadline(), now + SAVE_DELAY + SAVE_PERIOD);
        // The same session is not written again.
        fs::remove_file(&path).unwrap();
        file.save(&session, now + SAVE_DELAY * 2);
        assert!(!path.exists());
        file.save(&Session::new(Vec::new()), now + SAVE_DELAY * 3);
        assert_eq!(load(&path), Some(Session::new(Vec::new())));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_process_at_a_time_has_the_session() {
        let dir = temp_dir("lock");
        let path = dir.join("state/session.json");
        let now = Instant::now();
        let first = SessionFile::claim(path.clone(), now);
        assert!(first.is_some());
        assert!(dir.join("state/session.json.lock").is_file());
        // A lock is per open file, so this stands for a second process.
        assert!(SessionFile::claim(path.clone(), now).is_none());
        drop(first);
        // Free once it is closed: in every process, so a program another
        // test thread starts may hold it until it runs (the lock file is
        // closed on exec).
        let again = (0..200).find_map(|_| {
            let claimed = SessionFile::claim(path.clone(), now);
            if claimed.is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            claimed
        });
        assert!(again.is_some());
        // Something that cannot be locked: no session rather than a hang.
        let fifo = dir.join("fifo.json");
        mkfifo(&dir.join("fifo.json.lock"));
        assert!(SessionFile::claim(fifo, now).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_session_file_can_be_named_in_the_environment() {
        // Read only: tests run in parallel, so the variable is not set
        // here; with it unset the state directory is used.
        if std::env::var_os(SESSION_FILE_ENV).is_none() {
            let default = meltty_config::default_config_path();
            let path = session_path(default.as_deref()).unwrap();
            assert!(path.ends_with("meltty/session.json"), "{}", path.display());
        }
    }

    #[test]
    fn each_config_file_has_a_session_of_its_own() {
        let dir = temp_dir("profiles");
        let default = dir.join("meltty/meltty.toml");
        fs::create_dir_all(dir.join("meltty")).unwrap();
        let name = |config: &Path| session_file_name(Some(config), Some(&default));
        assert_eq!(name(&default), "session.json");
        assert_eq!(session_file_name(None, Some(&default)), "session.json");
        // Without a default (no home directory), any file is another.
        let lone = session_file_name(Some(&default), None);
        assert!(lone.starts_with("session-meltty-"), "{lone}");
        // The default file by another path, existing or not.
        let link = dir.join("link");
        std::os::unix::fs::symlink(dir.join("meltty"), &link).unwrap();
        assert_eq!(name(&link.join("meltty.toml")), "session.json");
        fs::write(&default, "").unwrap();
        assert_eq!(name(&link.join("meltty.toml")), "session.json");
        // Others, by name and path.
        let work = name(&dir.join("meltty/work.toml"));
        assert!(
            work.starts_with("session-work-") && work.ends_with(".json"),
            "{work}"
        );
        assert_eq!(work.len(), "session-work-01234567.json".len());
        let other = name(&dir.join("elsewhere/work.toml"));
        assert_ne!(work, other, "a file of the same name elsewhere");
        assert_eq!(name(&link.join("work.toml")), work);
        // Whatever the file is called, the name stays a plain file name.
        let odd = name(Path::new(
            "/x/../My Profile ✨ with a long name of many words.toml",
        ));
        assert!(
            odd.starts_with("session-My_Profile___with_a_long_name_of-"),
            "{odd}"
        );
        assert!(!odd.contains('/'));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_hash_of_a_path_stays_the_same() {
        // FNV-1a's published test vectors: a session file keeps its name
        // across releases.
        assert_eq!(fnv1a("".as_ref()), 0x811c_9dc5);
        assert_eq!(fnv1a("a".as_ref()), 0xe40c_292c);
        assert_eq!(fnv1a("foobar".as_ref()), 0xbf9c_f968);
    }
}
