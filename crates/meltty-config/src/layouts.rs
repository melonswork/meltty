//! Named layouts, `[layouts.NAME]`: windows, their tabs and each tab's
//! splits, with what every pane runs and where. `meltty --layout NAME`
//! and the palette's Open Layout… open one; Save Layout As… writes one.
//!
//! In the file a layout is `tabs = [ … ]` (one window) or
//! `windows = [{ tabs = [ … ] }, …]`. A tab is a pane or a split: a pane
//! has `cwd`, `command`, `name`, `color` and `focus`; a split has
//! `split = "right" | "down"` and `panes`, each a pane or a split again,
//! with an optional `size` in percent. `cwd` and `color` written on a
//! layout, window, tab or split apply to the panes inside that set none.
//!
//! The loader ([`crate::load`]) reads each layout on its own: one that is
//! not valid is reported and left out, the others load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::Deserialize;

use crate::color::Rgb;
use crate::load::{Seg, key};
use crate::path::{expand_tilde, tilde_path};

/// Most layouts a config may have.
pub const MAX_LAYOUTS: usize = 100;

/// Longest layout name, in characters.
pub const MAX_LAYOUT_NAME: usize = 64;

/// Most windows of a layout.
pub const MAX_LAYOUT_WINDOWS: usize = 16;

/// Most tabs of a window of a layout.
pub const MAX_LAYOUT_TABS: usize = 64;

/// Most panes of a tab of a layout.
pub const MAX_LAYOUT_PANES: usize = 32;

/// Most panes of a layout in all (each starts a program on a
/// pseudo-terminal, of which the system has a few hundred).
pub const MAX_LAYOUT_TOTAL_PANES: usize = 128;

/// How deep splits may nest in a tab of a layout.
pub const MAX_LAYOUT_DEPTH: usize = 8;

/// Longest tab or pane name of a layout, in characters: as long as a
/// saved session keeps them, so Save Layout As… writes them whole.
pub const MAX_LAYOUT_TITLE: usize = 256;

/// Most arguments of a pane's `command`, the program included: as many
/// as meltty reads of a running program's, so Save Layout As… can write
/// any foreground job.
pub const MAX_COMMAND_ARGS: usize = 256;

/// Most bytes of a pane's `command`, its arguments together (as many as
/// meltty reads of a running program's).
pub const MAX_COMMAND_BYTES: usize = 64 * 1024;

/// Longest `cwd`, in bytes.
pub const MAX_LAYOUT_PATH: usize = 4096;

/// The colour names a layout may give a pane, as `pane_color` offers
/// them; each stands for the theme's colour of that name.
pub const PANE_COLOR_NAMES: [&str; 8] = [
    "red", "orange", "yellow", "green", "blue", "purple", "pink", "grey",
];

/// A named layout: the windows it opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The windows, at least one.
    pub windows: Vec<LayoutWindow>,
}

/// A window of a [`Layout`].
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutWindow {
    /// The tabs, at least one.
    pub tabs: Vec<LayoutTab>,
    /// The tab shown first (the tab of the first pane with `focus`).
    pub active: usize,
}

/// A tab of a [`LayoutWindow`].
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutTab {
    /// The tab's name (as `rename_tab` gives it).
    pub name: Option<String>,
    /// Its panes and splits.
    pub root: LayoutNode,
    /// The pane with the focus, in tree order (left to right, top to
    /// bottom).
    pub focused: usize,
}

/// A pane, or panes side by side or stacked.
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutNode {
    /// One pane.
    Pane(LayoutPane),
    /// Two or more parts laid out along `direction`.
    Split {
        /// Side by side (`Right`) or stacked (`Down`).
        direction: SplitDirection,
        /// The parts with the share of the space each gets; the shares
        /// add up to 1.
        parts: Vec<(f64, LayoutNode)>,
    },
}

/// How a split lays out its parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SplitDirection {
    /// Side by side, the first on the left.
    Right,
    /// Stacked, the first on top.
    Down,
}

impl SplitDirection {
    /// The name the config file uses.
    pub fn name(self) -> &'static str {
        match self {
            SplitDirection::Right => "right",
            SplitDirection::Down => "down",
        }
    }
}

/// A pane of a layout: what it runs and how it looks.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LayoutPane {
    /// Where it starts (`~` expanded, relative to the enclosing `cwd`);
    /// `None`: where new windows start.
    pub cwd: Option<PathBuf>,
    /// The program and its arguments, run without a shell; `None`: the
    /// shell.
    pub command: Option<Vec<String>>,
    /// The pane's name (as `rename_pane` gives it).
    pub name: Option<String>,
    /// The pane's colour (as `pane_color` gives it).
    pub color: Option<PaneColor>,
}

/// The colour of a pane in a layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaneColor {
    /// One of [`PANE_COLOR_NAMES`]: the theme's colour of that name.
    Named(&'static str),
    /// A colour of its own.
    Rgb(Rgb),
}

impl PaneColor {
    /// The text the config file uses: a name or `#rrggbb`.
    pub fn to_text(self) -> String {
        match self {
            PaneColor::Named(name) => name.to_owned(),
            PaneColor::Rgb(rgb) => rgb.to_string(),
        }
    }
}

impl FromStr for PaneColor {
    type Err = String;

    fn from_str(s: &str) -> Result<PaneColor, String> {
        let lower = s.trim().to_ascii_lowercase();
        let lower = if lower == "gray" {
            "grey".to_owned()
        } else {
            lower
        };
        if let Some(name) = PANE_COLOR_NAMES.iter().find(|n| **n == lower) {
            return Ok(PaneColor::Named(name));
        }
        s.parse().map(PaneColor::Rgb).map_err(|_| {
            format!(
                "invalid colour {s:?}, expected {} or \"#rrggbb\"",
                PANE_COLOR_NAMES.join(", ")
            )
        })
    }
}

impl Layout {
    /// Every pane of the layout, windows and tabs in order.
    pub fn panes(&self) -> impl Iterator<Item = &LayoutPane> {
        self.windows
            .iter()
            .flat_map(|w| &w.tabs)
            .flat_map(|t| t.root.panes())
    }
}

impl LayoutNode {
    /// The panes in tree order.
    pub fn panes(&self) -> Vec<&LayoutPane> {
        fn walk<'a>(node: &'a LayoutNode, out: &mut Vec<&'a LayoutPane>) {
            match node {
                LayoutNode::Pane(pane) => out.push(pane),
                LayoutNode::Split { parts, .. } => {
                    for (_, part) in parts {
                        walk(part, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(self, &mut out);
        out
    }
}

/// Whether `name` can name a layout: one line, not empty, at most
/// [`MAX_LAYOUT_NAME`] characters.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err("a layout needs a name of one line".to_owned());
    }
    if name.trim() != name {
        return Err(format!("layout name {name:?} starts or ends with a space"));
    }
    if name.chars().count() > MAX_LAYOUT_NAME {
        return Err(format!(
            "layout name {name:?} is longer than {MAX_LAYOUT_NAME} characters"
        ));
    }
    Ok(())
}

// ------------------------------------------------------------ reading

/// `[layouts.NAME]` as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawLayout {
    cwd: Option<String>,
    color: Option<String>,
    tabs: Option<Vec<RawNode>>,
    windows: Option<Vec<RawWindow>>,
}

/// A window of a layout as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawWindow {
    cwd: Option<String>,
    color: Option<String>,
    tabs: Vec<RawNode>,
}

/// A tab, a split or a pane as written; what it is follows from its keys.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawNode {
    name: Option<String>,
    cwd: Option<String>,
    command: Option<Vec<String>>,
    color: Option<String>,
    focus: bool,
    size: Option<f64>,
    split: Option<String>,
    panes: Option<Vec<RawNode>>,
}

/// A problem with a layout: where in the file and what.
pub(crate) type LayoutError = (Vec<Seg>, String);

/// What the panes inside a node get from the ones around it.
#[derive(Clone, Default)]
struct Inherited {
    cwd: Option<PathBuf>,
    color: Option<PaneColor>,
}

/// Check `raw` (at `path`, `layouts.NAME`) and resolve it: `cwd`s
/// expanded and inherited, colours parsed, sizes made shares.
pub(crate) fn resolve(
    raw: RawLayout,
    path: &[Seg],
    home: Option<&Path>,
) -> Result<Layout, LayoutError> {
    let at = path.to_vec();
    let top = inherit(&Inherited::default(), &raw.cwd, &raw.color, &at, home)?;
    let (windows, written) = match (raw.tabs, raw.windows) {
        (Some(_), Some(_)) => {
            return Err((at, "has both `tabs` and `windows`; give one".to_owned()));
        }
        (None, None) => {
            return Err((at, "needs `tabs` (or `windows`)".to_owned()));
        }
        (Some(tabs), None) => {
            let window = RawWindow {
                cwd: None,
                color: None,
                tabs,
            };
            (vec![window], false)
        }
        (None, Some(windows)) => (windows, true),
    };
    if windows.is_empty() || windows.len() > MAX_LAYOUT_WINDOWS {
        let mut at = at;
        at.push(key("windows"));
        return Err((at, format!("needs 1 to {MAX_LAYOUT_WINDOWS} windows")));
    }
    let mut out = Vec::with_capacity(windows.len());
    for (i, window) in windows.into_iter().enumerate() {
        let mut at = at.clone();
        if written {
            at.push(key("windows"));
            at.push(Seg::Index(i));
        }
        out.push(resolve_window(window, &top, &mut at, home)?);
    }
    let layout = Layout { windows: out };
    if layout.panes().count() > MAX_LAYOUT_TOTAL_PANES {
        return Err((at, format!("has more than {MAX_LAYOUT_TOTAL_PANES} panes")));
    }
    Ok(layout)
}

fn resolve_window(
    raw: RawWindow,
    outer: &Inherited,
    at: &mut Vec<Seg>,
    home: Option<&Path>,
) -> Result<LayoutWindow, LayoutError> {
    let inherited = inherit(outer, &raw.cwd, &raw.color, at, home)?;
    at.push(key("tabs"));
    if raw.tabs.is_empty() {
        return Err((at.clone(), "needs at least one tab".to_owned()));
    }
    if raw.tabs.len() > MAX_LAYOUT_TABS {
        return Err((
            at.clone(),
            format!("at most {MAX_LAYOUT_TABS} tabs are allowed"),
        ));
    }
    let mut tabs = Vec::with_capacity(raw.tabs.len());
    let mut active = None;
    for (i, tab) in raw.tabs.into_iter().enumerate() {
        at.push(Seg::Index(i));
        let name = title(tab.name.as_deref(), "name", at)?;
        if tab.size.is_some() {
            at.push(key("size"));
            return Err((at.clone(), "a tab has no size".to_owned()));
        }
        let mut focus = None;
        let mut count = 0;
        let root = resolve_node(
            RawNode { name: None, ..tab },
            &inherited,
            at,
            home,
            0,
            &mut count,
            &mut focus,
        )?;
        if focus.is_some() && active.is_none() {
            active = Some(i);
        }
        tabs.push(LayoutTab {
            name,
            root,
            focused: focus.unwrap_or(0),
        });
        at.pop();
    }
    at.pop();
    Ok(LayoutWindow {
        tabs,
        active: active.unwrap_or(0),
    })
}

/// Resolve a tab's root or a part of a split. `count` counts the panes
/// so far in the tab, `focus` gets the first with `focus = true`.
fn resolve_node(
    raw: RawNode,
    outer: &Inherited,
    at: &mut Vec<Seg>,
    home: Option<&Path>,
    depth: usize,
    count: &mut usize,
    focus: &mut Option<usize>,
) -> Result<LayoutNode, LayoutError> {
    let inherited = inherit(outer, &raw.cwd, &raw.color, at, home)?;
    if raw.split.is_none() && raw.panes.is_none() {
        let command = match raw.command {
            Some(command) => Some(check_command(command, at)?),
            None => None,
        };
        let name = title(raw.name.as_deref(), "name", at)?;
        if raw.focus && focus.is_none() {
            *focus = Some(*count);
        }
        *count += 1;
        if *count > MAX_LAYOUT_PANES {
            return Err((
                at.clone(),
                format!("a tab may have at most {MAX_LAYOUT_PANES} panes"),
            ));
        }
        return Ok(LayoutNode::Pane(LayoutPane {
            cwd: inherited.cwd,
            command,
            name,
            color: inherited.color,
        }));
    }
    // A split.
    for (key_name, given) in [
        ("command", raw.command.is_some()),
        ("name", raw.name.is_some()),
        ("focus", raw.focus),
    ] {
        if given {
            at.push(key(key_name));
            return Err((
                at.clone(),
                format!("a split has panes, not a `{key_name}` of its own"),
            ));
        }
    }
    let direction = match raw.split.as_deref() {
        None | Some("right") => SplitDirection::Right,
        Some("down") => SplitDirection::Down,
        Some(other) => {
            at.push(key("split"));
            return Err((
                at.clone(),
                format!("unknown split {other:?}, expected \"right\" or \"down\""),
            ));
        }
    };
    at.push(key("panes"));
    let Some(raw_parts) = raw.panes.filter(|p| !p.is_empty()) else {
        return Err((at.clone(), "a split needs `panes`".to_owned()));
    };
    if depth >= MAX_LAYOUT_DEPTH {
        return Err((
            at.clone(),
            format!("splits nest more than {MAX_LAYOUT_DEPTH} deep"),
        ));
    }
    let sizes: Vec<Option<f64>> = raw_parts.iter().map(|p| p.size).collect();
    let shares = shares(&sizes).map_err(|e| (at.clone(), e))?;
    let mut parts = Vec::with_capacity(raw_parts.len());
    for (i, (part, share)) in raw_parts.into_iter().zip(shares).enumerate() {
        at.push(Seg::Index(i));
        let node = resolve_node(
            RawNode { size: None, ..part },
            &inherited,
            at,
            home,
            depth + 1,
            count,
            focus,
        )?;
        at.pop();
        parts.push((share, node));
    }
    at.pop();
    Ok(match parts.len() {
        // A split of one pane is that pane.
        1 => parts
            .pop()
            .map(|(_, n)| n)
            .unwrap_or(LayoutNode::Pane(LayoutPane::default())),
        _ => LayoutNode::Split { direction, parts },
    })
}

/// The share of each part from the sizes written (percent): unsized
/// parts share what the sized ones leave equally. Sizes that leave
/// nothing are weights.
fn shares(sizes: &[Option<f64>]) -> Result<Vec<f64>, String> {
    for size in sizes.iter().flatten() {
        if !(size.is_finite() && *size > 0.0 && *size < 100.0) {
            return Err(format!("size {size} is not between 0 and 100 (percent)"));
        }
    }
    let given: f64 = sizes.iter().flatten().sum();
    let unsized_parts = sizes.iter().filter(|s| s.is_none()).count();
    if unsized_parts == 0 {
        return Ok(sizes.iter().flatten().map(|s| s / given).collect());
    }
    if given >= 100.0 {
        return Err(format!(
            "the sizes add up to {given}, leaving nothing for the parts without one"
        ));
    }
    let rest = (100.0 - given) / unsized_parts as f64;
    Ok(sizes.iter().map(|s| s.unwrap_or(rest) / 100.0).collect())
}

/// `outer` with the `cwd` and `color` written at `at` applied.
fn inherit(
    outer: &Inherited,
    cwd: &Option<String>,
    color: &Option<String>,
    at: &[Seg],
    home: Option<&Path>,
) -> Result<Inherited, LayoutError> {
    let mut out = outer.clone();
    if let Some(cwd) = cwd {
        let here = || {
            let mut p = at.to_vec();
            p.push(key("cwd"));
            p
        };
        if cwd.trim().is_empty() || cwd.len() > MAX_LAYOUT_PATH || cwd.contains('\0') {
            return Err((
                here(),
                format!("a directory of 1 to {MAX_LAYOUT_PATH} bytes without NUL"),
            ));
        }
        let path = expand_tilde(Path::new(cwd), home);
        out.cwd = Some(if path.is_absolute() {
            path
        } else {
            match outer.cwd.as_deref().or(home) {
                Some(base) => base.join(path),
                None => path,
            }
        });
    }
    if let Some(color) = color {
        let parsed = color.parse().map_err(|e| {
            let mut p = at.to_vec();
            p.push(key("color"));
            (p, e)
        })?;
        out.color = Some(parsed);
    }
    Ok(out)
}

/// A tab or pane name: one line, at most [`MAX_LAYOUT_TITLE`]
/// characters; empty is none.
fn title(name: Option<&str>, field: &str, at: &[Seg]) -> Result<Option<String>, LayoutError> {
    let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    if name.chars().any(char::is_control) || name.chars().count() > MAX_LAYOUT_TITLE {
        let mut p = at.to_vec();
        p.push(key(field));
        return Err((
            p,
            format!("a name of one line, at most {MAX_LAYOUT_TITLE} characters"),
        ));
    }
    Ok(Some(name.to_owned()))
}

fn check_command(command: Vec<String>, at: &[Seg]) -> Result<Vec<String>, LayoutError> {
    let here = || {
        let mut p = at.to_vec();
        p.push(key("command"));
        p
    };
    if command.first().is_none_or(|p| p.trim().is_empty()) {
        return Err((here(), "needs the program to run first".to_owned()));
    }
    if command.len() > MAX_COMMAND_ARGS {
        return Err((
            here(),
            format!("at most {MAX_COMMAND_ARGS} arguments are allowed"),
        ));
    }
    if command.iter().map(String::len).sum::<usize>() > MAX_COMMAND_BYTES {
        return Err((
            here(),
            format!("the arguments are longer than {MAX_COMMAND_BYTES} bytes together"),
        ));
    }
    if command.iter().any(|a| a.contains('\0')) {
        return Err((here(), "an argument holds a NUL".to_owned()));
    }
    Ok(command)
}

// ------------------------------------------------------------ writing

impl Layout {
    /// The layout as a `[layouts.NAME]` table: what is shared by all
    /// panes of a tab (or of the layout) is written once, paths under
    /// `home` start with `~`, and sizes are whole percents, left out
    /// where the parts are equal. Names are cut to [`MAX_LAYOUT_TITLE`]
    /// characters and directories longer than [`MAX_LAYOUT_PATH`] left
    /// out; `Err` says what else keeps the table from loading back (more
    /// panes in a tab than a layout may have, a command too long), so
    /// what is written always loads.
    pub fn to_toml(&self, home: Option<&Path>) -> Result<toml::Table, String> {
        let table = self.fitted(home).table(home);
        let raw: RawLayout = toml::Value::Table(table.clone())
            .try_into()
            .map_err(|e: toml::de::Error| e.message().trim().to_owned())?;
        resolve(raw, &[], home).map_err(|(_, message)| message)?;
        Ok(table)
    }

    /// The layout with what a layout cannot hold taken out: names cut
    /// short, directories too long left out.
    fn fitted(&self, home: Option<&Path>) -> Layout {
        fn fit_node(node: &mut LayoutNode, home: Option<&Path>) {
            match node {
                LayoutNode::Pane(pane) => {
                    pane.name = pane.name.as_deref().and_then(fit_title);
                    pane.cwd = pane
                        .cwd
                        .take()
                        .filter(|cwd| tilde_path(cwd, home).len() <= MAX_LAYOUT_PATH);
                }
                LayoutNode::Split { parts, .. } => {
                    for (_, part) in parts {
                        fit_node(part, home);
                    }
                }
            }
        }
        let mut layout = self.clone();
        for tab in layout.windows.iter_mut().flat_map(|w| &mut w.tabs) {
            tab.name = tab.name.as_deref().and_then(fit_title);
            fit_node(&mut tab.root, home);
        }
        layout
    }

    fn table(&self, home: Option<&Path>) -> toml::Table {
        let mut table = toml::Table::new();
        // The directory most panes start in is the layout's, when every
        // pane has one (a pane without would take it).
        let panes: Vec<&LayoutPane> = self.panes().collect();
        let cwds: Option<Vec<&PathBuf>> = panes.iter().map(|p| p.cwd.as_ref()).collect();
        let shared_cwd = cwds.and_then(|cwds| {
            let count = |dir: &PathBuf| cwds.iter().filter(|d| **d == dir).count();
            cwds.iter().copied().max_by_key(|dir| count(dir))
        });
        if let Some(cwd) = shared_cwd {
            table.insert("cwd".into(), tilde_path(cwd, home).into());
        }
        let shared = Shared { cwd: shared_cwd };
        let window = |w: &LayoutWindow| -> Vec<toml::Value> {
            w.tabs
                .iter()
                .enumerate()
                .map(|(i, tab)| {
                    let focus =
                        (i == w.active && (i, tab.focused) != (0, 0)).then_some(tab.focused);
                    toml::Value::Table(tab_table(tab, &shared, focus, home))
                })
                .collect()
        };
        match self.windows.as_slice() {
            [one] => {
                table.insert("tabs".into(), toml::Value::Array(window(one)));
            }
            windows => {
                let windows = windows
                    .iter()
                    .map(|w| {
                        let mut t = toml::Table::new();
                        t.insert("tabs".into(), toml::Value::Array(window(w)));
                        toml::Value::Table(t)
                    })
                    .collect();
                table.insert("windows".into(), toml::Value::Array(windows));
            }
        }
        table
    }
}

/// `name` as a layout can hold it: on one line, at most
/// [`MAX_LAYOUT_TITLE`] characters; `None` when nothing is left.
fn fit_title(name: &str) -> Option<String> {
    let line: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cut: String = line.trim().chars().take(MAX_LAYOUT_TITLE).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// What is written once for the whole layout.
struct Shared<'a> {
    cwd: Option<&'a PathBuf>,
}

/// `Some(value)` when every item is the same (`Some(None)`: all unset),
/// `None` when they differ or there are none.
fn common<T: PartialEq + Copy>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.all(|i| i == first).then_some(first)
}

fn tab_table(
    tab: &LayoutTab,
    shared: &Shared<'_>,
    focus: Option<usize>,
    home: Option<&Path>,
) -> toml::Table {
    let mut table = toml::Table::new();
    if let Some(name) = &tab.name {
        table.insert("name".into(), name.clone().into());
    }
    let panes = tab.root.panes();
    // A colour all panes share is the tab's.
    let color = common(panes.iter().map(|p| p.color)).flatten();
    if let Some(color) = color {
        table.insert("color".into(), color.to_text().into());
    }
    let mut index = 0;
    let context = Context {
        cwd: shared.cwd,
        color,
        focus,
        home,
    };
    match &tab.root {
        // In a tab of one pane, `name` names the tab: a pane with a name
        // of its own is the one part of the tab's `panes`.
        LayoutNode::Pane(pane) if pane.name.is_some() => {
            let mut part = toml::Table::new();
            node_into(&tab.root, &context, &mut index, &mut part);
            let parts = vec![toml::Value::Table(part)];
            table.insert("panes".into(), toml::Value::Array(parts));
        }
        root => node_into(root, &context, &mut index, &mut table),
    }
    table
}

/// What the panes of a tab need not write again.
struct Context<'a> {
    cwd: Option<&'a PathBuf>,
    color: Option<PaneColor>,
    focus: Option<usize>,
    home: Option<&'a Path>,
}

/// Write `node` into `table`: a pane's keys, or `split` and `panes`.
fn node_into(node: &LayoutNode, context: &Context<'_>, index: &mut usize, table: &mut toml::Table) {
    match node {
        LayoutNode::Pane(pane) => {
            if pane.cwd.as_ref() != context.cwd
                && let Some(cwd) = &pane.cwd
            {
                table.insert("cwd".into(), tilde_path(cwd, context.home).into());
            }
            if let Some(command) = &pane.command {
                let args = command.iter().map(|a| toml::Value::from(a.as_str()));
                table.insert("command".into(), toml::Value::Array(args.collect()));
            }
            if let Some(name) = &pane.name {
                table.insert("name".into(), name.clone().into());
            }
            if pane.color != context.color
                && let Some(color) = pane.color
            {
                table.insert("color".into(), color.to_text().into());
            }
            if context.focus == Some(*index) {
                table.insert("focus".into(), true.into());
            }
            *index += 1;
        }
        LayoutNode::Split { direction, parts } => {
            table.insert("split".into(), direction.name().into());
            let equal = parts
                .iter()
                .all(|(s, _)| (s * parts.len() as f64 - 1.0).abs() < 0.01);
            let parts = parts
                .iter()
                .map(|(share, part)| {
                    let mut t = toml::Table::new();
                    if !equal {
                        let percent = (share * 100.0).round().clamp(1.0, 99.0);
                        t.insert("size".into(), toml::Value::Integer(percent as i64));
                    }
                    node_into(part, context, index, &mut t);
                    toml::Value::Table(t)
                })
                .collect();
            table.insert("panes".into(), toml::Value::Array(parts));
        }
    }
}

/// The layouts of a config file: the valid ones, and the names of the
/// others.
#[derive(Debug, Default)]
pub(crate) struct ReadLayouts {
    /// The valid layouts, by name.
    pub(crate) layouts: BTreeMap<String, Layout>,
    /// The names of the layouts left out as not valid.
    pub(crate) left_out: Vec<String>,
}

/// Read every `[layouts.NAME]` of `value` (the `layouts` table) with
/// `read`, which deserializes one and reports its problems; the ones it
/// rejects are left out.
pub(crate) fn read_all(
    value: toml::Value,
    report: &mut dyn FnMut(Vec<Seg>, String),
    read: &mut dyn FnMut(toml::Value, &[Seg]) -> Option<RawLayout>,
    home: Option<&Path>,
) -> ReadLayouts {
    let root = vec![key("layouts")];
    let mut out = ReadLayouts::default();
    let toml::Value::Table(entries) = value else {
        report(
            root,
            format!(
                "expected a table of layouts, found {}; no layouts",
                value.type_str()
            ),
        );
        return out;
    };
    if entries.len() > MAX_LAYOUTS {
        report(
            root,
            format!(
                "{} layouts, at most {MAX_LAYOUTS} are allowed; no layouts",
                entries.len()
            ),
        );
        out.left_out = entries.into_iter().map(|(name, _)| name).collect();
        return out;
    }
    for (name, value) in entries {
        let mut at = root.clone();
        at.push(key(&name));
        if let Err(e) = check_name(&name) {
            report(at, format!("{e}; layout left out"));
            out.left_out.push(name);
            continue;
        }
        let Some(raw) = read(value, &at) else {
            out.left_out.push(name);
            continue;
        };
        match resolve(raw, &at, home) {
            Ok(layout) => {
                out.layouts.insert(name, layout);
            }
            Err((path, message)) => {
                report(path, format!("{message}; layout left out"));
                out.left_out.push(name);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(src: &str) -> Result<Layout, String> {
        let raw: RawLayout = toml::from_str(src).map_err(|e| e.to_string())?;
        resolve(raw, &[key("layouts"), key("t")], Some(Path::new("/home/u")))
            .map_err(|(_, message)| message)
    }

    fn pane(cwd: &str) -> LayoutPane {
        LayoutPane {
            cwd: Some(PathBuf::from(cwd)),
            ..LayoutPane::default()
        }
    }

    #[test]
    fn a_tab_is_a_pane_or_nested_splits() {
        let l = layout(concat!(
            "cwd = \"~/src\"\n",
            "[[tabs]]\nname = \"code\"\nsplit = \"right\"\npanes = [\n",
            "  { command = [\"nvim\", \".\"], size = 60, focus = true },\n",
            "  { split = \"down\", cwd = \"web\", panes = [{ command = [\"npm\", \"test\"] }, {}] },\n",
            "]\n",
            "[[tabs]]\ncolor = \"green\"\ncwd = \"/tmp\"\n",
        ))
        .unwrap();
        let [window] = l.windows.as_slice() else {
            panic!("{l:?}")
        };
        assert_eq!(window.active, 0);
        let [code, other] = window.tabs.as_slice() else {
            panic!()
        };
        assert_eq!(code.name.as_deref(), Some("code"));
        assert_eq!(code.focused, 0);
        let LayoutNode::Split { direction, parts } = &code.root else {
            panic!("{code:?}")
        };
        assert_eq!(*direction, SplitDirection::Right);
        assert!((parts[0].0 - 0.6).abs() < 1e-9 && (parts[1].0 - 0.4).abs() < 1e-9);
        let panes = code.root.panes();
        assert_eq!(panes.len(), 3);
        assert_eq!(panes[0].cwd.as_deref(), Some(Path::new("/home/u/src")));
        assert_eq!(
            panes[0].command.as_deref(),
            Some(&["nvim".to_owned(), ".".to_owned()][..])
        );
        assert_eq!(panes[1].cwd.as_deref(), Some(Path::new("/home/u/src/web")));
        assert_eq!(panes[2], &pane("/home/u/src/web"));
        let LayoutNode::Split { direction, parts } = &parts[1].1 else {
            panic!()
        };
        assert_eq!(*direction, SplitDirection::Down);
        assert!((parts[0].0 - 0.5).abs() < 1e-9);
        assert_eq!(
            other.root,
            LayoutNode::Pane(LayoutPane {
                color: Some(PaneColor::Named("green")),
                ..pane("/tmp")
            })
        );
    }

    #[test]
    fn windows_and_focus() {
        let l = layout(concat!(
            "[[windows]]\ntabs = [{}, { split = \"down\", panes = [{}, { focus = true }] }]\n",
            "[[windows]]\ncolor = \"#102030\"\ntabs = [{ name = \"x\" }]\n",
        ))
        .unwrap();
        assert_eq!(l.windows.len(), 2);
        assert_eq!((l.windows[0].active, l.windows[0].tabs[1].focused), (1, 1));
        let tab = &l.windows[1].tabs[0];
        assert_eq!(tab.name.as_deref(), Some("x"));
        let color = Rgb::new(0x10, 0x20, 0x30);
        assert_eq!(tab.root.panes()[0].color, Some(PaneColor::Rgb(color)));
    }

    #[test]
    fn sizes_become_shares() {
        assert_eq!(shares(&[None, None]).unwrap(), [0.5, 0.5]);
        let s = shares(&[Some(20.0), None, None]).unwrap();
        assert!((s[0] - 0.2).abs() < 1e-9 && (s[2] - 0.4).abs() < 1e-9);
        // All sized: weights.
        assert_eq!(shares(&[Some(30.0), Some(30.0)]).unwrap(), [0.5, 0.5]);
        assert!(shares(&[Some(60.0), Some(40.0), None]).is_err());
        assert!(shares(&[Some(0.0), None]).is_err());
        assert!(shares(&[Some(f64::NAN), None]).is_err());
        assert!(shares(&[Some(120.0)]).is_err());
    }

    #[test]
    fn bad_layouts_say_why() {
        let bad = [
            ("", "needs `tabs`"),
            ("tabs = []", "at least one tab"),
            ("tabs = [{}]\nwindows = [{ tabs = [{}] }]", "both"),
            (
                "tabs = [{ split = \"left\", panes = [{}, {}] }]",
                "unknown split",
            ),
            ("tabs = [{ split = \"down\" }]", "needs `panes`"),
            ("tabs = [{ split = \"down\", panes = [] }]", "needs `panes`"),
            ("tabs = [{ panes = [{}], command = [\"x\"] }]", "`command`"),
            ("tabs = [{ command = [] }]", "program"),
            ("tabs = [{ command = [\" \"] }]", "program"),
            ("tabs = [{ color = \"teal\" }]", "invalid colour"),
            ("tabs = [{ cwd = \"\" }]", "directory"),
            ("tabs = [{ name = \"a\\nb\" }]", "one line"),
            ("tabs = [{ size = 50 }]", "no size"),
            (
                "tabs = [{ panes = [{ size = 70 }, { size = 40 }, {}] }]",
                "add up",
            ),
        ];
        for (src, says) in bad {
            let e = layout(src).expect_err(src);
            assert!(e.contains(says), "{src}: {e}");
        }
        let many_panes = format!("tabs = [{{ panes = [{}] }}]", "{},".repeat(33));
        assert!(layout(&many_panes).unwrap_err().contains("at most 32"));
        let tab = format!("{{ panes = [{}] }},", "{},".repeat(30));
        let many_panes = format!("tabs = [{}]", tab.repeat(5));
        assert!(layout(&many_panes).unwrap_err().contains("more than 128"));
        let mut deep = "{}".to_owned();
        for _ in 0..9 {
            deep = format!("{{ panes = [{deep}, {{}}] }}");
        }
        assert!(
            layout(&format!("tabs = [{deep}]"))
                .unwrap_err()
                .contains("nest")
        );
        let long = format!("tabs = [{{ command = [\"{}\"] }}]", "a".repeat(5000));
        assert!(layout(&long).is_ok());
        let long = format!("tabs = [{{ command = [\"{}\"] }}]", "a".repeat(70_000));
        assert!(layout(&long).unwrap_err().contains("bytes together"));
        let many = format!("tabs = [{{ command = [{}] }}]", "\"a\",".repeat(257));
        assert!(layout(&many).unwrap_err().contains("at most 256 arguments"));
    }

    #[test]
    fn layout_names() {
        assert!(check_name("dev").is_ok());
        assert!(check_name("my layout ✓").is_ok());
        for bad in ["", " ", "a\nb", " dev", &"x".repeat(65)] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn colours_by_name_or_value() {
        assert_eq!("Gray".parse(), Ok(PaneColor::Named("grey")));
        assert_eq!("blue".parse(), Ok(PaneColor::Named("blue")));
        assert_eq!("#fff".parse(), Ok(PaneColor::Rgb(Rgb::new(255, 255, 255))));
        assert!("teal".parse::<PaneColor>().is_err());
        assert_eq!(PaneColor::Named("pink").to_text(), "pink");
        assert_eq!(PaneColor::Rgb(Rgb::new(1, 2, 3)).to_text(), "#010203");
    }

    #[test]
    fn writing_shares_what_panes_have_in_common() {
        let src = concat!(
            "cwd = \"~/src\"\n",
            "[[tabs]]\nname = \"code\"\ncolor = \"blue\"\nsplit = \"right\"\npanes = [\n",
            "  { command = [\"nvim\"], size = 60 },\n",
            "  { split = \"down\", panes = [{ cwd = \"/tmp\", name = \"t\" }, { focus = true }] },\n",
            "]\n",
            "[[tabs]]\n",
        );
        let l = layout(src).unwrap();
        let table = l.to_toml(Some(Path::new("/home/u"))).unwrap();
        let text = toml::to_string(&table).unwrap();
        assert!(text.contains("cwd = \"~/src\""), "{text}");
        assert!(text.contains("color = \"blue\""), "{text}");
        assert!(text.contains("size = 60"), "{text}");
        assert!(!text.contains("size = 50"), "equal parts: {text}");
        assert!(text.contains("focus = true"), "{text}");
        assert_eq!(layout(&text).unwrap(), l, "{text}");
    }

    /// `l` written and read back.
    fn round_trip(l: &Layout) -> Layout {
        let table = l.to_toml(Some(Path::new("/home/u"))).unwrap();
        let text = toml::to_string(&table).unwrap();
        layout(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
    }

    fn one_tab(name: Option<&str>, root: LayoutNode) -> Layout {
        Layout {
            windows: vec![LayoutWindow {
                tabs: vec![LayoutTab {
                    name: name.map(str::to_owned),
                    root,
                    focused: 0,
                }],
                active: 0,
            }],
        }
    }

    #[test]
    fn a_tab_of_one_named_pane_keeps_both_names() {
        let named = LayoutPane {
            name: Some("solo".into()),
            ..pane("/tmp")
        };
        for tab in [Some("two"), None] {
            let l = one_tab(tab, LayoutNode::Pane(named.clone()));
            let text = toml::to_string(&l.to_toml(None).unwrap()).unwrap();
            assert_eq!(round_trip(&l), l, "{text}");
        }
        // A pane without a name is written in the tab, as before.
        let l = one_tab(Some("two"), LayoutNode::Pane(pane("/tmp")));
        let table = l.to_toml(None).unwrap();
        assert!(!table["tabs"][0].as_table().unwrap().contains_key("panes"));
        assert_eq!(round_trip(&l), l);
    }

    #[test]
    fn what_a_layout_cannot_hold_is_cut_short_or_refused() {
        // Names are cut short, directories too long left out.
        let long_name = "n".repeat(300);
        let deep = format!("/{}", "d/".repeat(MAX_LAYOUT_PATH));
        let l = one_tab(
            Some(&format!("a\tb{long_name}")),
            LayoutNode::Pane(LayoutPane {
                name: Some(long_name.clone()),
                ..pane(&deep)
            }),
        );
        let back = round_trip(&l);
        let tab = &back.windows[0].tabs[0];
        let name = tab.name.as_deref().unwrap();
        assert_eq!(name.chars().count(), MAX_LAYOUT_TITLE);
        assert!(name.starts_with("a b"), "{name}");
        let LayoutNode::Pane(p) = &tab.root else {
            panic!("{back:?}")
        };
        assert_eq!(p.name.as_deref(), Some(&long_name[..MAX_LAYOUT_TITLE]));
        assert_eq!(p.cwd, None);
        // As many arguments as a running program shows load back.
        let args: Vec<String> = (0..MAX_COMMAND_ARGS)
            .map(|i| format!("/dev/null{i}"))
            .collect();
        let l = one_tab(
            None,
            LayoutNode::Pane(LayoutPane {
                command: Some(args),
                ..LayoutPane::default()
            }),
        );
        assert_eq!(round_trip(&l), l);
        // What cannot load back is not written.
        let mut too_many = l.clone();
        if let LayoutNode::Pane(p) = &mut too_many.windows[0].tabs[0].root {
            p.command.as_mut().unwrap().push("one more".into());
        }
        let e = too_many.to_toml(None).unwrap_err();
        assert!(e.contains("at most 256 arguments"), "{e}");
        let panes = (0..=MAX_LAYOUT_PANES)
            .map(|_| (1.0 / 33.0, LayoutNode::Pane(LayoutPane::default())))
            .collect();
        let wide = one_tab(
            None,
            LayoutNode::Split {
                direction: SplitDirection::Right,
                parts: panes,
            },
        );
        let e = wide.to_toml(None).unwrap_err();
        assert!(e.contains("at most 32 panes"), "{e}");
    }
}
