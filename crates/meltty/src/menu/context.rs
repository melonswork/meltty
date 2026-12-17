//! The context menu: about what was right-clicked, not everything there
//! is (ADR 0008). [`detect`] finds what is under the pointer (or the
//! cursor) in a pane, [`context_menu`] builds the menu for it:
//!
//! - a header naming it: the real target of an OSC 8 link (its text can
//!   say anything), a URL, a file, a git commit, an image, a command;
//! - a section per thing found: a link (open, copy), a file (open,
//!   reveal, edit in a split, copy the path) or a directory (a split or
//!   tab there), a git commit (copy, `git show` in a split), an image
//!   (copy, save, open), the command block (copy its command and output,
//!   select the output, run it again in a split), the selection (copy,
//!   with colours, search the web, find it);
//! - always: paste (and the paste history), quick select; the pane's
//!   place (splits, zoom, broadcast, Move Pane ▸, close) with Pane ▸
//!   holding the pane itself (rename, colour, watches), rotating and the
//!   scrollback in a pager, so the menu stays short; Terminal State;
//! - the menus of the menu bar, where nothing else opens them (Linux
//!   without the unified title row's menu button).
//!
//! [`pane_menu`] is the menu of a pane's title bar: the pane's part of
//! it with Pane ▸ opened out, the pane itself first.
//!
//! Detection only looks: a path counts when the file exists, a hash
//! when the pane's directory is in a git work tree (a `.git` above it,
//! no subprocess). Nothing runs until an item is chosen.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use meltty_config::schema::CONTEXT_PLACEHOLDERS;
use meltty_config::{Action, ContextAction, ContextOn, Platform, Rgb, RunIn};
use meltty_term::{CommandInfo, Point, Terminal};

use super::modes::{TermState, terminal_state_menu};
use super::{Entry, Item, Keys, MAX_TITLE, Menu, MenuCommand, Submenu, shorten, shorten_middle};
use crate::input::smart;
use crate::links::{self, Target as LinkTarget};

/// The most paste history entries the menu lists.
pub const PASTE_HISTORY_ITEMS: usize = 10;

/// The longest selection the menu keeps (for searching the web and the
/// `{selection}` placeholder), in bytes.
pub const MAX_SELECTION: usize = 64 * 1024;

/// The longest header, in characters: a long URL or path keeps its
/// start and end around "…" (the menu is at most 480 pt wide).
pub const MAX_HEADER: usize = 48;

/// How many directories up a `.git` is looked for.
const MAX_GIT_DEPTH: usize = 64;

/// A link under the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkHit {
    /// Its target: what an OSC 8 link points to, or the URL in the text.
    pub uri: String,
    /// An OSC 8 hyperlink (whose text need not be its target).
    pub hyperlink: bool,
    /// What opening it does, if it may open.
    pub opens: Option<LinkTarget>,
}

/// A file or directory named under the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathHit {
    /// The path, made absolute against the pane's directory.
    pub path: PathBuf,
    /// A directory.
    pub dir: bool,
    /// Opening it would run something (it is only revealed).
    pub runs: bool,
    /// The `:LINE` after it in the text.
    pub line: Option<u32>,
    /// The `:COLUMN` after that.
    pub column: Option<u32>,
}

/// An image under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageHit {
    /// Its key in the terminal's image store.
    pub key: u64,
    /// Its size in pixels.
    pub width: u32,
    /// Its height.
    pub height: u32,
}

/// The shell command whose block the pointer is in (OSC 133).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandHit {
    /// The first line of its block, to find it again.
    pub line: u64,
    /// Its command line, if known.
    pub text: Option<String>,
    /// How it exited.
    pub exit_code: Option<i32>,
    /// How long it ran.
    pub duration: Option<Duration>,
    /// It finished (else it is running).
    pub finished: bool,
    /// It has output to copy or select.
    pub has_output: bool,
    /// The screen shows `text` where it was typed, every character of it
    /// visible: only then is it run again. The command line a shell
    /// sends with its output mark is shown nowhere, and any program can
    /// print a command block.
    pub shown: bool,
}

/// What the context menu is about.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Target {
    /// A link.
    pub link: Option<LinkHit>,
    /// A file or directory that exists.
    pub path: Option<PathHit>,
    /// A git commit hash, in a git work tree.
    pub hash: Option<String>,
    /// An image.
    pub image: Option<ImageHit>,
    /// The command block.
    pub command: Option<CommandHit>,
    /// The selected text (cut at [`MAX_SELECTION`]).
    pub selection: Option<String>,
    /// The pane's working directory.
    pub cwd: Option<PathBuf>,
}

/// Where in a pane the menu was opened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    /// The cell (absolute line).
    pub point: Point,
    /// The pixel in the cell grid (from its top left corner), for
    /// images.
    pub pixel: (f32, f32),
}

/// What is at `spot` in `term`, with the pane's directory `cwd` and the
/// home directory `home` for relative paths, and `is_local` saying
/// whether a `file:` URL's host is this machine.
pub fn detect(
    term: &mut Terminal,
    spot: Spot,
    cwd: Option<&Path>,
    home: Option<&Path>,
    is_local: impl Fn(&str) -> bool,
) -> Target {
    let point = spot.point;
    let link = term.link_at(point).map(|link| {
        let uri = link.uri().to_owned();
        LinkHit {
            opens: links::uri_target(&uri, &is_local),
            hyperlink: matches!(link, meltty_term::Link::Hyperlink { .. }),
            uri,
        }
    });
    // A file named by a link opens like a path in the text.
    let path = match &link {
        Some(LinkHit {
            opens: Some(target),
            ..
        }) => path_hit(target.clone(), None, None),
        Some(_) => None,
        None => smart::path_at(term, point).and_then(|(_, _, text)| {
            let target = links::path_target(&text, cwd, home)?;
            let (line, column) = line_suffix(&text);
            path_hit(target, line, column)
        }),
    };
    let hash = if link.is_none() && path.is_none() {
        hash_at(term, point).filter(|_| cwd.is_some_and(in_git_work_tree))
    } else {
        None
    };
    let image = image_at(term, spot.pixel);
    let command = term
        .command_at(point.line)
        .and_then(|c| command_hit(term, c));
    let selection = term
        .selection_text()
        .filter(|t| !t.trim().is_empty())
        .map(|t| cut(t, MAX_SELECTION));
    Target {
        link,
        path,
        hash,
        image,
        command,
        selection,
        cwd: cwd.map(Path::to_path_buf),
    }
}

/// `text` cut to at most `max` bytes, at a character boundary.
fn cut(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// A [`PathHit`] for the file or directory `target` opens or reveals
/// (only revealed: opening it would run something), if it exists.
/// `None` for a URL.
fn path_hit(target: LinkTarget, line: Option<u32>, column: Option<u32>) -> Option<PathHit> {
    let (path, runs) = match target {
        LinkTarget::Open(path) => (path, false),
        LinkTarget::Reveal(path) => (path, true),
        LinkTarget::Url(_) => return None,
    };
    let meta = std::fs::metadata(&path).ok()?;
    Some(PathHit {
        dir: meta.is_dir(),
        runs: runs && !meta.is_dir(),
        line,
        column,
        path,
    })
}

/// The `:LINE` and `:LINE:COLUMN` an editor or compiler puts after a
/// file name.
pub fn line_suffix(text: &str) -> (Option<u32>, Option<u32>) {
    let mut numbers = Vec::new();
    let mut rest = text;
    for _ in 0..2 {
        match rest.rsplit_once(':') {
            Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => {
                numbers.push(tail.parse::<u32>().ok());
                rest = head;
            }
            _ => break,
        }
    }
    match numbers.as_slice() {
        [line] => (*line, None),
        [column, line] => (*line, *column),
        _ => (None, None),
    }
}

/// The git hash under `point`: 7 to 40 hex digits, a word of its own,
/// with a digit in it (and a letter, so numbers are not hashes).
pub fn hash_at(term: &Terminal, point: Point) -> Option<String> {
    let row = term.grid().line(point.line)?;
    let cells = row.cells();
    let is_hex = |i: usize| cells.get(i).is_some_and(|c| c.c.is_ascii_hexdigit());
    if !is_hex(point.col) {
        return None;
    }
    let mut start = point.col;
    while start > 0 && is_hex(start - 1) {
        start -= 1;
    }
    let mut end = point.col + 1;
    while is_hex(end) {
        end += 1;
    }
    // Part of a longer word (`0x1f`, `abc123def_g`) is not a hash.
    let word = |i: usize| {
        cells
            .get(i)
            .is_some_and(|c| c.c.is_alphanumeric() || c.c == '_')
    };
    if (start > 0 && word(start - 1)) || word(end) {
        return None;
    }
    let hash: String = cells[start..end].iter().map(|c| c.c).collect();
    is_commit_hash(&hash).then(|| hash.to_ascii_lowercase())
}

/// Whether `word`, a word of its own, looks like a git commit hash: 7
/// to 40 hex digits with a digit in it (and a letter, so numbers are
/// not hashes).
pub fn is_commit_hash(word: &str) -> bool {
    let digits = word.bytes().any(|b| b.is_ascii_digit());
    let letters = word.bytes().any(|b| b.is_ascii_alphabetic());
    (7..=40).contains(&word.len())
        && word.bytes().all(|b| b.is_ascii_hexdigit())
        && digits
        && letters
}

/// Whether `dir` is inside a git work tree: a `.git` (directory, or file
/// of a worktree or submodule) in it or a directory above.
pub fn in_git_work_tree(dir: &Path) -> bool {
    dir.ancestors()
        .take(MAX_GIT_DEPTH)
        .any(|d| d.join(".git").exists())
}

/// The image drawn at `pixel` (topmost first), if any.
fn image_at(term: &mut Terminal, (x, y): (f32, f32)) -> Option<ImageHit> {
    let mut draws = Vec::new();
    term.image_draws(Instant::now(), &mut draws);
    draws.sort_by_key(|d| std::cmp::Reverse(d.z));
    let draw = draws.into_iter().find(|d| {
        let r = d.dst;
        (r.x..r.x + r.width).contains(&x) && (r.y..r.y + r.height).contains(&y)
    })?;
    let pixels = term.image_pixels(draw.image)?;
    Some(ImageHit {
        key: draw.image,
        width: pixels.width,
        height: pixels.height,
    })
}

/// What the menu shows of `command`: nothing while it is the prompt
/// being typed at (it has not run: no output mark, no end), or when
/// there is neither a command line nor output to show.
fn command_hit(term: &Terminal, command: &CommandInfo) -> Option<CommandHit> {
    let ran = command.output.is_some()
        || command.started.is_some()
        || command.end.is_some()
        || command.finished.is_some();
    if !ran {
        return None;
    }
    let text = term.command_text(command);
    let on_screen = term.command_text_on_screen(command);
    let has_output = term.command_output(command).is_some();
    if text.is_none() && !has_output {
        return None;
    }
    Some(CommandHit {
        line: command.first_line().unwrap_or_default(),
        shown: text
            .as_deref()
            .is_some_and(|text| shows(on_screen.as_deref(), text)),
        text,
        exit_code: command.exit_code,
        duration: command.duration(),
        finished: command.end.is_some() || command.finished.is_some(),
        has_output,
    })
}

/// Whether `screen`, a command line as the screen shows it, shows the
/// command line `text`: the same, or followed by blanks and more (a
/// right prompt).
pub fn shows(screen: Option<&str>, text: &str) -> bool {
    match screen.and_then(|screen| screen.strip_prefix(text)) {
        Some(rest) => rest.is_empty() || rest.starts_with(char::is_whitespace),
        None => false,
    }
}

/// Something only the context menu does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextCommand {
    /// Open a link with the desktop.
    OpenLink(LinkTarget),
    /// Put text on the clipboard.
    Copy(String),
    /// Open a file with its application.
    Open(PathBuf),
    /// Show a file in the file manager.
    Reveal(PathBuf),
    /// Run a program in a new split (in a directory).
    Split(Vec<OsString>, Option<PathBuf>),
    /// A new split with a shell in a directory.
    SplitHere(PathBuf),
    /// A new tab with a shell in a directory.
    TabHere(PathBuf),
    /// A new split in a directory, typing a command line (one line, no
    /// control characters) into its shell, so the shell stays when the
    /// command ends.
    TypeInSplit(String, Option<PathBuf>),
    /// Copy an image to the clipboard.
    CopyImage(u64),
    /// Save an image to a file.
    SaveImage(u64),
    /// Open an image in the default viewer.
    OpenImage(u64),
    /// Copy the output of the command whose block starts at a line.
    CopyOutput(u64),
    /// Copy its command line and output.
    CopyCommandAndOutput(u64),
    /// Select its output.
    SelectOutput(u64),
    /// Open a web search for the text.
    SearchWeb(String),
    /// Search every pane for the text: find in all panes, opened afresh
    /// with it as the query.
    FindInAllPanes(String),
    /// Paste text from the paste history.
    Paste(Arc<str>),
    /// Give the pane a colour (`None`: none), as `pane_color` does.
    PaneColor(Option<Rgb>),
    /// A `[[context_menu.actions]]` program, its placeholders filled in,
    /// in a directory, run where it says.
    Run(Vec<OsString>, Option<PathBuf>, RunIn),
    /// Copy mode's `y`: copy its selection (the cursor's line without
    /// one) and leave copy mode.
    CopyModeYank,
}

/// What the menu needs besides the target.
#[derive(Debug, Clone)]
pub struct Env<'a> {
    /// Keys and their platform.
    pub keys: Keys<'a>,
    /// Panes in the tab.
    pub panes: usize,
    /// Tabs in the window.
    pub tabs: usize,
    /// Windows.
    pub windows: usize,
    /// The focused pane is zoomed.
    pub zoomed: bool,
    /// Input goes to every pane.
    pub broadcasting: bool,
    /// The pane is watched for activity.
    pub watch_activity: bool,
    /// The pane is watched for silence.
    pub watch_silence: bool,
    /// The colours `pane_color` offers, by name.
    pub colors: Vec<(&'static str, Option<Rgb>)>,
    /// The pane's own colour (`pane_color` or the program's OSC 6).
    pub color: Option<Rgb>,
    /// The paste history, newest first.
    pub history: Vec<Arc<str>>,
    /// The pane's modes.
    pub terminal: TermState,
    /// `context_menu.search_url`: `{query}` is the search.
    pub search_url: &'a str,
    /// `$VISUAL`, else `$EDITOR`, if set.
    pub editor: Option<&'a str>,
    /// `[[context_menu.actions]]`.
    pub actions: &'a [ContextAction],
    /// The menus of the menu bar, where the window has neither a menu bar
    /// nor a menu button to open them (Linux with the window manager's
    /// title bar): the menu ends with them.
    pub menus: Option<Menu>,
    /// Copy mode is on in the pane: whether it has a selection (VISUAL).
    pub copy_mode: Option<bool>,
}

fn item(title: impl Into<String>, command: ContextCommand) -> Item {
    Item::Entry(Entry::new(title, MenuCommand::Context(command)))
}

/// The context menu for `target`.
pub fn context_menu(target: &Target, env: &Env<'_>) -> Menu {
    use ContextCommand as C;
    let mut menu = Menu::new();
    if let Some(header) = header(target) {
        menu.section([Item::Header(header)]);
    }
    if let Some(visual) = env.copy_mode {
        menu.section(copy_mode_items(visual, env));
    }
    if let Some(link) = &target.link {
        let open = Entry::new(
            "Open Link",
            match &link.opens {
                Some(t) => MenuCommand::Context(C::OpenLink(t.clone())),
                None => MenuCommand::Context(C::Copy(link.uri.clone())),
            },
        )
        // A link that may not open says so by being there, disabled.
        .enabled(link.opens.is_some());
        menu.section([
            Item::Entry(open),
            item("Copy Link", C::Copy(link.uri.clone())),
        ]);
    }
    if let Some(path) = &target.path {
        menu.section(path_items(path, env));
    }
    if let Some(hash) = &target.hash {
        // Typed into a shell: git's pager would end the split with it.
        let show = format!("git show {hash}");
        menu.section([
            item("Copy Hash", C::Copy(hash.clone())),
            item(
                "Show in New Split",
                C::TypeInSplit(show, target.cwd.clone()),
            ),
        ]);
    }
    if let Some(image) = &target.image {
        menu.section([
            item("Copy Image", C::CopyImage(image.key)),
            item("Save Image As…", C::SaveImage(image.key)),
            item("Open in Default Viewer", C::OpenImage(image.key)),
        ]);
    }
    if let Some(command) = &target.command {
        menu.section(command_items(command, target));
    }
    if let Some(selection) = &target.selection {
        let mut items = vec![
            env.keys.item(Action::Copy),
            env.keys.item(Action::CopyWithColors),
        ];
        if let Some(url) = search_url(env.search_url, selection) {
            items.push(item("Search the Web", C::SearchWeb(url)));
        }
        if let Some(query) = crate::find_all::query_of(selection) {
            items.push(env.keys.item(Action::UseSelectionForFind));
            let find = Entry::new(
                "Find in All Panes",
                MenuCommand::Context(C::FindInAllPanes(query)),
            );
            items.push(Item::Entry(
                env.keys.with_keys_of(find, &Action::FindInAllPanes),
            ));
        }
        menu.section(items);
    }
    menu.section(custom_items(target, env.actions));
    let mut clipboard = vec![env.keys.item(Action::Paste)];
    if !env.history.is_empty() {
        clipboard.push(Item::Submenu(Submenu {
            title: "Paste from History".into(),
            menu: history_menu(env),
            role: None,
        }));
    }
    clipboard.push(env.keys.item(Action::QuickSelect));
    menu.section(clipboard);
    // Short: what is used most, the rest of the pane in Pane ▸.
    let mut pane = place_items(env);
    pane.extend(move_item(env));
    pane.push(Item::Submenu(Submenu {
        title: "Pane".into(),
        menu: more_menu(env),
        role: None,
    }));
    pane.push(env.keys.item(Action::ClosePane));
    menu.section(pane);
    menu.section([terminal_state(env)]);
    menus_section(&mut menu, env);
    menu
}

/// The menu of a pane's title bar (`panes.handles = "title_bars"`): what
/// the context menu has about the pane, Pane ▸ opened out, the pane
/// itself first, under a header with its `title`.
pub fn pane_menu(title: &str, env: &Env<'_>) -> Menu {
    let mut menu = Menu::new();
    menu.section([Item::Header(shorten(title, MAX_HEADER))]);
    menu.section(own_items(env));
    let mut place = place_items(env);
    place.extend(rotate_item(env));
    place.extend(move_item(env));
    place.push(env.keys.item(Action::ClosePane));
    menu.section(place);
    menu.section([env.keys.item(Action::OpenScrollback), terminal_state(env)]);
    menus_section(&mut menu, env);
    menu
}

/// Copy mode's own: copying the cursor's line as `y` does without a
/// selection (with one, Copy among the selection's items copies it and
/// leaves, as `y` does), and leaving copy mode.
fn copy_mode_items(visual: bool, env: &Env<'_>) -> Vec<Item> {
    let mut items = Vec::new();
    if !visual {
        items.push(item("Copy Line", ContextCommand::CopyModeYank));
    }
    let mut exit = env.keys.entry(Action::CopyMode);
    "Exit Copy Mode".clone_into(&mut exit.title);
    items.push(Item::Entry(exit));
    items
}

/// Paste from History ▸: the newest entries, then Clear History.
fn history_menu(env: &Env<'_>) -> Menu {
    let mut history = Menu::new();
    for text in env.history.iter().take(PASTE_HISTORY_ITEMS) {
        history.push(item(
            crate::paste_history::preview(text),
            ContextCommand::Paste(Arc::clone(text)),
        ));
    }
    let mut clear = env.keys.entry(Action::ClearPasteHistory);
    clear.title = "Clear History".into();
    history.section([Item::Entry(clear)]);
    history
}

/// The pane's place: splits, zoom and broadcast when it has neighbours.
fn place_items(env: &Env<'_>) -> Vec<Item> {
    let mut items = vec![
        env.keys.item(Action::SplitRight),
        env.keys.item(Action::SplitDown),
    ];
    let neighbours = env.panes > 1;
    if neighbours {
        items.push(Item::Entry(
            env.keys.entry(Action::ToggleZoom).checked(env.zoomed),
        ));
        items.push(Item::Entry(
            env.keys
                .entry(Action::ToggleBroadcastInput)
                .checked(env.broadcasting),
        ));
    }
    items
}

/// Move Pane ▸ with the moves that can take the pane somewhere, if any.
fn move_item(env: &Env<'_>) -> Option<Item> {
    let neighbours = env.panes > 1;
    let others = neighbours || env.tabs > 1 || env.windows > 1;
    let mut moves = Menu::new();
    for (action, useful) in [
        (Action::MovePaneToNewTab, neighbours),
        (Action::MovePaneToNewWindow, neighbours || env.tabs > 1),
        (Action::SwapPaneWith, others),
        (Action::MovePaneTo, others),
    ] {
        if useful {
            moves.push(env.keys.item(action));
        }
    }
    (!moves.is_empty()).then(|| {
        Item::Submenu(Submenu {
            title: "Move Pane".into(),
            menu: moves,
            role: None,
        })
    })
}

/// Rotate Panes Clockwise, when the pane has neighbours.
fn rotate_item(env: &Env<'_>) -> Option<Item> {
    (env.panes > 1).then(|| env.keys.item(Action::RotatePanes))
}

/// Pane ▸ of the context menu: the pane itself (its name, colour and
/// watches), then rotating the tab's panes and its scrollback in a pager.
fn more_menu(env: &Env<'_>) -> Menu {
    let mut menu = Menu::new();
    menu.section(own_items(env));
    let mut more: Vec<Item> = rotate_item(env).into_iter().collect();
    more.push(env.keys.item(Action::OpenScrollback));
    menu.section(more);
    menu
}

/// The pane itself: its name, its colour, its watches.
fn own_items(env: &Env<'_>) -> Vec<Item> {
    let mut colors = Menu::new();
    for &(name, color) in &env.colors {
        colors.push(Item::Entry(
            Entry::new(name, MenuCommand::Context(ContextCommand::PaneColor(color)))
                .checked(color == env.color),
        ));
    }
    vec![
        env.keys.item(Action::RenamePane),
        Item::Submenu(Submenu {
            title: "Pane Colour".into(),
            menu: colors,
            role: None,
        }),
        Item::Entry(
            env.keys
                .entry(Action::WatchActivity)
                .checked(env.watch_activity),
        ),
        Item::Entry(
            env.keys
                .entry(Action::WatchSilence)
                .checked(env.watch_silence),
        ),
    ]
}

/// Terminal State ▸: the modes the pane's program turned on.
fn terminal_state(env: &Env<'_>) -> Item {
    Item::Submenu(Submenu {
        title: "Terminal State".into(),
        menu: terminal_state_menu(&env.terminal, &env.keys),
        role: None,
    })
}

/// Menus ▸, last, where nothing else opens the menu bar's menus.
fn menus_section(menu: &mut Menu, env: &Env<'_>) {
    if let Some(menus) = &env.menus {
        menu.section([Item::Submenu(Submenu {
            title: "Menus".into(),
            menu: menus.clone(),
            role: None,
        })]);
    }
}

/// The header naming what was hit, the most specific first.
fn header(target: &Target) -> Option<String> {
    if let Some(link) = &target.link {
        return Some(shorten_middle(&link.uri, MAX_HEADER));
    }
    if let Some(path) = &target.path {
        let mut name = path.path.display().to_string();
        if let Some(line) = path.line {
            name.push_str(&format!(":{line}"));
        }
        return Some(shorten_middle(&name, MAX_HEADER));
    }
    if let Some(hash) = &target.hash {
        return Some(format!("Commit {hash}"));
    }
    if let Some(image) = &target.image {
        return Some(format!("Image {}×{}", image.width, image.height));
    }
    target.command.as_ref().map(command_header)
}

/// "`cargo test` · exit 1 · 12.3 s".
fn command_header(command: &CommandHit) -> String {
    let mut parts = Vec::new();
    parts.push(match &command.text {
        Some(text) => format!("`{}`", shorten(text, 32)),
        None => "Command".to_owned(),
    });
    if command.finished {
        if let Some(code) = command.exit_code {
            parts.push(format!("exit {code}"));
        }
        if let Some(duration) = command.duration {
            parts.push(format_duration(duration));
        }
    } else if command.text.is_some() {
        parts.push("running".to_owned());
    }
    parts.join(" · ")
}

/// "850 ms", "12.3 s", "4 min 5 s", "2 h 3 min".
pub fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    let s = d.as_secs();
    if ms < 1000 {
        format!("{ms} ms")
    } else if s < 60 {
        format!("{:.1} s", d.as_secs_f64())
    } else if s < 3600 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    }
}

/// The `[[context_menu.actions]]` offered on `target`: those whose `on`
/// it is, with a value for every placeholder they use.
fn custom_items(target: &Target, actions: &[ContextAction]) -> Vec<Item> {
    actions
        .iter()
        .filter(|action| is_on(action.on, target) && action.check().is_ok())
        .filter_map(|action| {
            let argv = action
                .run
                .iter()
                .map(|arg| fill(arg, target))
                .collect::<Option<Vec<_>>>()?;
            let command = ContextCommand::Run(argv, target.cwd.clone(), action.run_in);
            Some(item(shorten(&action.title, MAX_TITLE), command))
        })
        .collect()
}

/// Whether `target` is something `on` names.
fn is_on(on: ContextOn, target: &Target) -> bool {
    match on {
        ContextOn::Link => target.link.is_some(),
        ContextOn::Path => target.path.is_some(),
        ContextOn::File => target.path.as_ref().is_some_and(|p| !p.dir),
        ContextOn::Directory => target.path.as_ref().is_some_and(|p| p.dir),
        ContextOn::Hash => target.hash.is_some(),
        ContextOn::Selection => target.selection.is_some(),
        ContextOn::Command => target.command.as_ref().is_some_and(|c| c.text.is_some()),
        ContextOn::Always => true,
    }
}

/// `arg` with its placeholders replaced by their values at `target`,
/// still one argument (nothing is split or quoted: no shell sees it);
/// `None` when a placeholder it uses has no value there. Braces that are
/// not a placeholder stay as they are.
pub fn fill(arg: &str, target: &Target) -> Option<OsString> {
    let mut out = OsString::new();
    let mut rest = arg;
    while let Some(open) = rest.find('{') {
        out.push(&rest[..open]);
        let after = &rest[open + 1..];
        match after.split_once('}') {
            Some((name, tail)) if CONTEXT_PLACEHOLDERS.contains(&name) => {
                out.push(placeholder(name, target)?);
                rest = tail;
            }
            _ => {
                out.push("{");
                rest = after;
            }
        }
    }
    out.push(rest);
    Some(out)
}

/// What placeholder `name` stands for at `target`.
fn placeholder(name: &str, target: &Target) -> Option<OsString> {
    let text = |s: &str| Some(OsString::from(s));
    match name {
        "url" => text(&target.link.as_ref()?.uri),
        "path" => Some(target.path.as_ref()?.path.clone().into_os_string()),
        "line" => text(&target.path.as_ref()?.line?.to_string()),
        "column" => text(&target.path.as_ref()?.column?.to_string()),
        "hash" => text(target.hash.as_ref()?),
        "selection" => text(target.selection.as_ref()?),
        "cwd" => Some(target.cwd.clone()?.into_os_string()),
        "command" => text(target.command.as_ref()?.text.as_ref()?),
        _ => None,
    }
}

/// A file: open (unless that would run it), reveal, edit, copy; a
/// directory: a split or tab there, copy.
fn path_items(path: &PathHit, env: &Env<'_>) -> Vec<Item> {
    use ContextCommand as C;
    let copy = item("Copy Path", C::Copy(path.path.display().to_string()));
    if path.dir {
        return vec![
            item("New Split Here", C::SplitHere(path.path.clone())),
            item("New Tab Here", C::TabHere(path.path.clone())),
            copy,
        ];
    }
    let mut items = Vec::new();
    if !path.runs {
        items.push(item("Open", C::Open(path.path.clone())));
    }
    let reveal = match env.keys.platform {
        Platform::MacOs => "Reveal in Finder",
        Platform::Linux => "Show in File Manager",
    };
    items.push(item(reveal, C::Reveal(path.path.clone())));
    if let Some(argv) = env
        .editor
        .and_then(|e| editor_argv(e, &path.path, path.line, path.column))
    {
        let dir = path.path.parent().map(Path::to_path_buf);
        items.push(item("Open in Editor", C::Split(argv, dir)));
    }
    items.push(copy);
    items
}

/// The command block: copy its command, output or both, select the
/// output, run it again.
fn command_items(command: &CommandHit, target: &Target) -> Vec<Item> {
    use ContextCommand as C;
    let mut items = Vec::new();
    if let Some(text) = &command.text {
        items.push(item("Copy Command", C::Copy(text.clone())));
    }
    if command.has_output {
        items.push(item("Copy Output", C::CopyOutput(command.line)));
        if command.text.is_some() {
            items.push(item(
                "Copy Command and Output",
                C::CopyCommandAndOutput(command.line),
            ));
        }
        items.push(item("Select Output", C::SelectOutput(command.line)));
    }
    if let Some(text) = &command.text
        && command.finished
        && command.shown
        && is_one_line(text)
    {
        items.push(item(
            "Run Again in New Split",
            C::TypeInSplit(text.clone(), target.cwd.clone()),
        ));
    }
    items
}

/// Whether `text` can be typed as one command line: no line breaks or
/// other control characters, which would run more than one line.
pub fn is_one_line(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_control)
}

/// The web search URL for `query`: `template` with `{query}` replaced by
/// the query, percent-encoded. `None` unless the result is an `http` or
/// `https` URL.
pub fn search_url(template: &str, query: &str) -> Option<String> {
    let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if query.is_empty() {
        return None;
    }
    let query = cut(query, 2048);
    let url = template.replace("{query}", &percent_encode(&query));
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then_some(url)
}

/// Everything but unreserved characters as `%XX` (UTF-8).
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Editors that take `+LINE FILE`.
const PLUS_LINE: [&str; 9] = [
    "vi", "vim", "nvim", "gvim", "mvim", "nano", "emacs", "micro", "kak",
];

/// Editors that take `FILE:LINE[:COLUMN]` (VS Code after `-g`).
const COLON_LINE: [&str; 7] = [
    "hx",
    "helix",
    "zed",
    "code",
    "code-insiders",
    "codium",
    "subl",
];

/// The command that opens `path` at `line` (and `column`) in `editor`
/// (`$VISUAL` or `$EDITOR`, a program and its arguments split at
/// blanks): `+LINE FILE` for vi, vim, nvim, nano, emacs and micro,
/// `FILE:LINE` for hx, zed, code and subl, just the file for others.
/// `None` for an empty `editor`.
pub fn editor_argv(
    editor: &str,
    path: &Path,
    line: Option<u32>,
    column: Option<u32>,
) -> Option<Vec<OsString>> {
    let mut argv: Vec<OsString> = editor.split_whitespace().map(OsString::from).collect();
    let program = Path::new(argv.first()?)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match line {
        Some(line) if PLUS_LINE.contains(&program.as_str()) => {
            argv.push(format!("+{line}").into());
            argv.push(path.into());
        }
        Some(line) if COLON_LINE.contains(&program.as_str()) => {
            if program.starts_with("code") || program == "codium" {
                argv.push("-g".into());
            }
            let mut arg = path.as_os_str().to_owned();
            arg.push(format!(":{line}"));
            if let Some(column) = column {
                arg.push(format!(":{column}"));
            }
            argv.push(arg);
        }
        _ => argv.push(path.into()),
    }
    Some(argv)
}

#[cfg(test)]
mod tests {
    use meltty_config::Keybindings;
    use meltty_term::{TermConfig, TermSize};

    use super::*;

    fn env<'a>(table: &'a Keybindings) -> Env<'a> {
        Env {
            keys: Keys {
                keybindings: table,
                platform: Platform::Linux,
            },
            panes: 1,
            tabs: 1,
            windows: 1,
            zoomed: false,
            broadcasting: false,
            watch_activity: false,
            watch_silence: false,
            colors: vec![("None", None), ("Red", Some(Rgb::new(204, 0, 0)))],
            color: None,
            history: Vec::new(),
            terminal: TermState::default(),
            search_url: "https://www.google.com/search?q={query}",
            editor: Some("nvim"),
            actions: &[],
            menus: None,
            copy_mode: None,
        }
    }

    fn outline(target: &Target) -> Vec<String> {
        let table = Keybindings::defaults(Platform::Linux);
        context_menu(target, &env(&table)).outline()
    }

    /// The items every menu ends with.
    const ALWAYS: [&str; 9] = [
        "Paste",
        "Quick Select",
        "---",
        "Split Pane Right",
        "Split Pane Down",
        "Pane ▸",
        "Close Pane",
        "---",
        "Terminal State ▸",
    ];

    fn with_always(items: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = items.iter().map(|s| s.to_string()).collect();
        if !out.is_empty() {
            out.push("---".into());
        }
        out.extend(ALWAYS.iter().map(|s| s.to_string()));
        out
    }

    #[test]
    fn on_nothing_the_menu_has_paste_the_pane_and_terminal_state() {
        assert_eq!(outline(&Target::default()), with_always(&[]));
    }

    #[test]
    fn on_a_link() {
        let target = Target {
            link: Some(LinkHit {
                uri: "https://example.com/x".into(),
                hyperlink: true,
                opens: Some(LinkTarget::Url("https://example.com/x".into())),
            }),
            ..Target::default()
        };
        assert_eq!(
            outline(&target),
            with_always(&["[https://example.com/x]", "---", "Open Link", "Copy Link"])
        );
        // A link that may not open is there, disabled.
        let target = Target {
            link: Some(LinkHit {
                uri: "javascript:alert(1)".into(),
                hyperlink: true,
                opens: None,
            }),
            ..Target::default()
        };
        let table = Keybindings::defaults(Platform::Linux);
        let menu = context_menu(&target, &env(&table));
        assert!(!menu.entries()[0].enabled);
        assert_eq!(menu.entries()[1].title, "Copy Link");
    }

    #[test]
    fn on_a_file_and_a_directory() {
        let file = Target {
            path: Some(PathHit {
                path: "/src/main.rs".into(),
                dir: false,
                runs: false,
                line: Some(12),
                column: None,
            }),
            ..Target::default()
        };
        assert_eq!(
            outline(&file),
            with_always(&[
                "[/src/main.rs:12]",
                "---",
                "Open",
                "Show in File Manager",
                "Open in Editor",
                "Copy Path",
            ])
        );
        let table = Keybindings::defaults(Platform::Linux);
        let menu = context_menu(&file, &env(&table));
        let edit = menu
            .entries()
            .into_iter()
            .find(|e| e.title == "Open in Editor")
            .unwrap()
            .command
            .clone();
        assert_eq!(
            edit,
            MenuCommand::Context(ContextCommand::Split(
                vec!["nvim".into(), "+12".into(), "/src/main.rs".into()],
                Some("/src".into())
            ))
        );
        // A script is only revealed.
        let script = Target {
            path: Some(PathHit {
                runs: true,
                line: None,
                ..file.path.clone().unwrap()
            }),
            ..Target::default()
        };
        assert!(!outline(&script).contains(&"Open".to_owned()));
        let dir = Target {
            path: Some(PathHit {
                path: "/src".into(),
                dir: true,
                runs: false,
                line: None,
                column: None,
            }),
            ..Target::default()
        };
        assert_eq!(
            outline(&dir),
            with_always(&[
                "[/src]",
                "---",
                "New Split Here",
                "New Tab Here",
                "Copy Path"
            ])
        );
    }

    #[test]
    fn on_a_hash_an_image_and_a_command() {
        let target = Target {
            hash: Some("cb1e517".into()),
            cwd: Some("/repo".into()),
            ..Target::default()
        };
        assert_eq!(
            outline(&target),
            with_always(&["[Commit cb1e517]", "---", "Copy Hash", "Show in New Split"])
        );
        let table = Keybindings::defaults(Platform::Linux);
        let menu = context_menu(&target, &env(&table));
        assert_eq!(
            menu.entries()[1].command,
            MenuCommand::Context(ContextCommand::TypeInSplit(
                "git show cb1e517".into(),
                Some("/repo".into())
            ))
        );
        let image = Target {
            image: Some(ImageHit {
                key: 7,
                width: 1200,
                height: 800,
            }),
            ..Target::default()
        };
        assert_eq!(
            outline(&image),
            with_always(&[
                "[Image 1200×800]",
                "---",
                "Copy Image",
                "Save Image As…",
                "Open in Default Viewer",
            ])
        );
        let command = Target {
            command: Some(CommandHit {
                line: 40,
                text: Some("cargo test".into()),
                exit_code: Some(1),
                duration: Some(Duration::from_millis(12_340)),
                finished: true,
                has_output: true,
                shown: true,
            }),
            ..Target::default()
        };
        assert_eq!(
            outline(&command),
            with_always(&[
                "[`cargo test` · exit 1 · 12.3 s]",
                "---",
                "Copy Command",
                "Copy Output",
                "Copy Command and Output",
                "Select Output",
                "Run Again in New Split",
            ])
        );
        // Running: its command line to copy, nothing to run again yet.
        let running = Target {
            command: Some(CommandHit {
                line: 50,
                text: Some("sleep 10".into()),
                exit_code: None,
                duration: None,
                finished: false,
                has_output: false,
                shown: true,
            }),
            ..Target::default()
        };
        assert_eq!(
            outline(&running),
            with_always(&["[`sleep 10` · running]", "---", "Copy Command"])
        );
        // More than one line is never typed.
        let mut hidden = command.clone();
        if let Some(c) = &mut hidden.command {
            c.text = Some("ls\nrm -rf ~".into());
        }
        assert!(!outline(&hidden).contains(&"Run Again in New Split".to_owned()));
        assert!(is_one_line("cargo test -- --nocapture"));
        assert!(!is_one_line("a\tb") && !is_one_line(""));
        // Nor a command line the screen does not show.
        let mut unseen = command.clone();
        if let Some(c) = &mut unseen.command {
            c.shown = false;
        }
        let outline = outline(&unseen);
        assert!(!outline.contains(&"Run Again in New Split".to_owned()));
        assert!(outline.contains(&"Copy Command".to_owned()));
    }

    #[test]
    fn a_command_line_is_shown_when_the_screen_has_it_as_typed() {
        assert!(shows(Some("cargo test"), "cargo test"));
        // A right prompt after it.
        assert!(shows(Some("cargo test      ~/src main"), "cargo test"));
        // More than the screen shows, or something else.
        assert!(!shows(Some("ls -la"), "ls -la; touch PWNED"));
        assert!(!shows(Some("ls; rm x"), "ls"));
        assert!(!shows(Some("echo"), "ls"));
        assert!(!shows(None, "ls"));
    }

    #[test]
    fn on_a_selection_with_history_and_more_panes() {
        let table = Keybindings::defaults(Platform::Linux);
        let mut env = env(&table);
        env.panes = 2;
        env.zoomed = true;
        env.watch_activity = true;
        env.history = vec!["one".into(), "two\nlines".into()];
        let target = Target {
            selection: Some("hello world".into()),
            ..Target::default()
        };
        let menu = context_menu(&target, &env);
        assert_eq!(
            menu.outline(),
            [
                "Copy",
                "Copy with Colours",
                "Search the Web",
                "Use Selection for Find",
                "Find in All Panes",
                "---",
                "Paste",
                "Paste from History ▸",
                "Quick Select",
                "---",
                "Split Pane Right",
                "Split Pane Down",
                "✓ Zoom Pane",
                "Broadcast Input",
                "Move Pane ▸",
                "Pane ▸",
                "Close Pane",
                "---",
                "Terminal State ▸",
            ]
        );
        assert_eq!(
            submenu(&menu, "Pane").outline(),
            [
                "Rename Pane…",
                "Pane Colour ▸",
                "✓ Watch for Activity",
                "Watch for Silence",
                "---",
                "Rotate Panes Clockwise",
                "Open Scrollback in Pager",
            ]
        );
        let entries = menu.entries();
        assert_eq!(entries[0].keys, ["Ctrl", "Shift", "C"], "key chips");
        assert_eq!(
            entries[2].command,
            MenuCommand::Context(ContextCommand::SearchWeb(
                "https://www.google.com/search?q=hello%20world".into()
            ))
        );
        assert_eq!(
            entries[3].command,
            MenuCommand::Action(Action::UseSelectionForFind)
        );
        assert_eq!(
            entries[4].command,
            MenuCommand::Context(ContextCommand::FindInAllPanes("hello world".into()))
        );
        // Its keys are find_in_all_panes's (Linux: Super+Shift+F first).
        assert_eq!(entries[4].keys, ["Shift", "Super", "F"]);
        let history = menu.submenu(&[7]).unwrap();
        assert_eq!(
            history.outline(),
            ["one", "two↵lines", "---", "Clear History"]
        );
        assert_eq!(
            history.entries()[1].command,
            MenuCommand::Context(ContextCommand::Paste("two\nlines".into()))
        );
        assert_eq!(
            history.entries()[2].command,
            MenuCommand::Action(Action::ClearPasteHistory)
        );
    }

    #[test]
    fn copy_mode_has_its_own_items() {
        let table = Keybindings::defaults(Platform::Linux);
        let mut env = env(&table);
        env.copy_mode = Some(false);
        let menu = context_menu(&Target::default(), &env);
        let outline = menu.outline();
        assert_eq!(outline[..3], ["Copy Line", "Exit Copy Mode", "---"]);
        let entries = menu.entries();
        assert_eq!(
            entries[0].command,
            MenuCommand::Context(ContextCommand::CopyModeYank)
        );
        assert_eq!(entries[1].command, MenuCommand::Action(Action::CopyMode));
        assert_eq!(entries[1].keys, ["Ctrl", "Shift", "Space"]);
        // With a selection, the selection's Copy copies it (as `y`).
        env.copy_mode = Some(true);
        let target = Target {
            selection: Some("selected".into()),
            ..Target::default()
        };
        let outline = context_menu(&target, &env).outline();
        assert_eq!(outline[..3], ["Exit Copy Mode", "---", "Copy"]);
    }

    /// The submenu titled `title` (without "▸") of `menu`.
    fn submenu<'m>(menu: &'m Menu, title: &str) -> &'m Menu {
        menu.items
            .iter()
            .find_map(|item| match item {
                Item::Submenu(s) if s.title == title => Some(&s.menu),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {title} ▸ in {:?}", menu.outline()))
    }

    #[test]
    fn move_pane_offers_only_where_the_pane_can_go() {
        let table = Keybindings::defaults(Platform::Linux);
        let mut env = env(&table);
        let has_move = |env: &Env<'_>| {
            context_menu(&Target::default(), env)
                .outline()
                .contains(&"Move Pane ▸".to_owned())
        };
        // Alone in its window, the only window: nowhere to go.
        assert!(!has_move(&env));
        // Another window: swap with or move beside a pane there.
        env.windows = 2;
        let menu = context_menu(&Target::default(), &env);
        assert_eq!(
            submenu(&menu, "Move Pane").outline(),
            ["Swap Pane With…", "Move Pane To…"]
        );
        // Another tab: into a window of its own too.
        env.windows = 1;
        env.tabs = 2;
        let menu = context_menu(&Target::default(), &env);
        assert_eq!(
            submenu(&menu, "Move Pane").outline(),
            [
                "Move Pane to New Window",
                "Swap Pane With…",
                "Move Pane To…"
            ]
        );
        // A neighbour: everything, with its keys.
        env.panes = 2;
        let menu = context_menu(&Target::default(), &env);
        let moves = submenu(&menu, "Move Pane");
        assert_eq!(
            moves.outline(),
            [
                "Move Pane to New Tab",
                "Move Pane to New Window",
                "Swap Pane With…",
                "Move Pane To…"
            ]
        );
        assert_eq!(
            moves.entries()[2].command,
            MenuCommand::Action(Action::SwapPaneWith)
        );
    }

    #[test]
    fn pane_colour_checks_the_pane_s_own() {
        let table = Keybindings::defaults(Platform::Linux);
        let mut env = env(&table);
        let red = Some(Rgb::new(204, 0, 0));
        let colors = |env: &Env<'_>| {
            let menu = context_menu(&Target::default(), env);
            submenu(submenu(&menu, "Pane"), "Pane Colour").clone()
        };
        assert_eq!(colors(&env).outline(), ["✓ None", "Red"]);
        env.color = red;
        assert_eq!(colors(&env).outline(), ["None", "✓ Red"]);
        assert_eq!(
            colors(&env).entries()[1].command,
            MenuCommand::Context(ContextCommand::PaneColor(red))
        );
        // A colour of the program's own (OSC 6) is none of them.
        env.color = Some(Rgb::new(1, 2, 3));
        assert_eq!(colors(&env).outline(), ["None", "Red"]);
        // The title bar's menu has the same, at the top.
        env.color = red;
        let menu = pane_menu("x", &env);
        assert_eq!(submenu(&menu, "Pane Colour").outline(), ["None", "✓ Red"]);
    }

    #[test]
    fn the_menu_on_an_empty_spot_stays_short() {
        let table = Keybindings::defaults(Platform::Linux);
        let mut env = env(&table);
        let items = |env: &Env<'_>| {
            let menu = context_menu(&Target::default(), env);
            menu.outline().iter().filter(|i| *i != "---").count()
        };
        // As short as before Move Pane ▸ and Pane ▸ (8 items alone, 10
        // with neighbours): the rest of the pane is one item.
        assert_eq!(items(&env), 7);
        env.panes = 2;
        env.tabs = 2;
        env.windows = 2;
        assert_eq!(items(&env), 10);
        // Everything about the pane is still there, a level down.
        let menu = context_menu(&Target::default(), &env);
        let mut titles: Vec<String> = menu.outline();
        for sub in ["Pane", "Move Pane"] {
            titles.extend(submenu(&menu, sub).outline());
        }
        for title in [
            "Rename Pane…",
            "Pane Colour ▸",
            "Watch for Activity",
            "Watch for Silence",
            "Rotate Panes Clockwise",
            "Open Scrollback in Pager",
            "Swap Pane With…",
            "Move Pane To…",
            "Move Pane to New Tab",
            "Move Pane to New Window",
        ] {
            assert!(titles.iter().any(|t| t == title), "no {title}");
        }
    }

    #[test]
    fn a_title_bar_s_menu_is_about_the_pane_itself_first() {
        let table = Keybindings::defaults(Platform::Linux);
        let mut env = env(&table);
        env.panes = 2;
        env.watch_silence = true;
        let menu = pane_menu("vim\tnotes.md", &env);
        assert_eq!(
            menu.outline(),
            [
                "[vim notes.md]",
                "---",
                "Rename Pane…",
                "Pane Colour ▸",
                "Watch for Activity",
                "✓ Watch for Silence",
                "---",
                "Split Pane Right",
                "Split Pane Down",
                "Zoom Pane",
                "Broadcast Input",
                "Rotate Panes Clockwise",
                "Move Pane ▸",
                "Close Pane",
                "---",
                "Open Scrollback in Pager",
                "Terminal State ▸",
            ]
        );
    }

    #[test]
    fn without_a_menu_button_the_menus_come_last() {
        let table = Keybindings::defaults(Platform::Linux);
        let mut env = env(&table);
        let keys = Keys {
            keybindings: &table,
            platform: Platform::Linux,
        };
        let bar = crate::menu::bar::linux_menu(&keys, &crate::menu::bar::BarState::default());
        env.menus = Some(bar.clone());
        let menu = context_menu(&Target::default(), &env);
        let outline = menu.outline();
        assert_eq!(
            outline[outline.len() - 5..],
            ["Close Pane", "---", "Terminal State ▸", "---", "Menus ▸"]
        );
        let menus = menu.submenu(&[menu.items.len() - 1]).unwrap();
        assert_eq!(menus.outline(), bar.outline());
        assert_eq!(menus.outline()[0], "Shell ▸");
    }

    #[test]
    fn line_suffixes() {
        assert_eq!(line_suffix("src/a.rs:12"), (Some(12), None));
        assert_eq!(line_suffix("src/a.rs:12:5"), (Some(12), Some(5)));
        assert_eq!(line_suffix("src/a.rs"), (None, None));
        assert_eq!(line_suffix("a:b:1:2:3"), (Some(2), Some(3)));
        assert_eq!(line_suffix("x:99999999999"), (None, None));
    }

    #[test]
    fn editors_get_the_line_their_way() {
        let p = Path::new("/a b/f.rs");
        let argv = |e: &str, l, c| {
            editor_argv(e, p, l, c)
                .unwrap()
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(argv("vim", Some(3), None), ["vim", "+3", "/a b/f.rs"]);
        assert_eq!(
            argv("/usr/bin/emacs -nw", Some(3), Some(4)),
            ["/usr/bin/emacs", "-nw", "+3", "/a b/f.rs"]
        );
        assert_eq!(argv("hx", Some(3), Some(4)), ["hx", "/a b/f.rs:3:4"]);
        assert_eq!(
            argv("code -w", Some(3), None),
            ["code", "-w", "-g", "/a b/f.rs:3"]
        );
        assert_eq!(argv("subl", Some(3), None), ["subl", "/a b/f.rs:3"]);
        assert_eq!(argv("ed", Some(3), None), ["ed", "/a b/f.rs"]);
        assert_eq!(argv("nvim", None, None), ["nvim", "/a b/f.rs"]);
        assert_eq!(editor_argv("  ", p, None, None), None);
    }

    #[test]
    fn web_searches_are_encoded_and_only_http() {
        let google = "https://www.google.com/search?q={query}";
        assert_eq!(
            search_url(google, "  a&b  ünï\n").as_deref(),
            Some("https://www.google.com/search?q=a%26b%20%C3%BCn%C3%AF")
        );
        assert_eq!(search_url(google, "   "), None);
        assert_eq!(search_url("file:///etc/{query}", "x"), None);
        assert_eq!(search_url("javascript:{query}", "x"), None);
        let long = search_url(google, &"x".repeat(100_000)).unwrap();
        assert!(long.len() < 3000);
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_millis(850)), "850 ms");
        assert_eq!(format_duration(Duration::from_millis(12_340)), "12.3 s");
        assert_eq!(format_duration(Duration::from_secs(245)), "4 min 5 s");
        assert_eq!(format_duration(Duration::from_secs(7380)), "2 h 3 min");
    }

    fn term(input: &[u8]) -> Terminal {
        let mut t = Terminal::new(TermSize::new(40, 6), TermConfig::default());
        t.advance(input);
        t
    }

    fn spot(t: &Terminal, col: usize, row: usize) -> Spot {
        Spot {
            point: t.viewport_point(col, row),
            pixel: (0.0, 0.0),
        }
    }

    #[test]
    fn detects_links_and_their_real_target() {
        let mut t =
            term(b"see \x1b]8;;https://evil.example/\x1b\\https://bank.example\x1b]8;;\x1b\\ now");
        let s = spot(&t, 6, 0);
        let target = detect(&mut t, s, None, None, |_| true);
        let link = target.link.unwrap();
        assert_eq!(link.uri, "https://evil.example/", "the real target");
        assert!(link.hyperlink);
        let mut t = term(b"go to https://example.com/page ok");
        let s = spot(&t, 10, 0);
        let link = detect(&mut t, s, None, None, |_| true).link.unwrap();
        assert_eq!(link.uri, "https://example.com/page");
        assert!(!link.hyperlink);
    }

    #[test]
    fn detects_files_directories_and_hashes_in_a_work_tree() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/f.rs"), "x").unwrap();
        let cwd = Some(dir.path());
        let mut t = term(b"error at sub/f.rs:3:9 here\r\nsee sub/ ok\r\ncommit cb1e517 x\r\nnum 1234567 0xdeadbee1");
        let s = spot(&t, 12, 0);
        let path = detect(&mut t, s, cwd, None, |_| true).path.unwrap();
        assert_eq!(path.path, dir.path().join("sub/f.rs"));
        assert_eq!(
            (path.line, path.column, path.dir),
            (Some(3), Some(9), false)
        );
        let s = spot(&t, 5, 1);
        assert!(detect(&mut t, s, cwd, None, |_| true).path.unwrap().dir);
        let s = spot(&t, 9, 2);
        let hash = detect(&mut t, s, cwd, None, |_| true).hash;
        assert_eq!(hash.as_deref(), Some("cb1e517"));
        // Numbers and part of a word are not hashes.
        let s = spot(&t, 6, 3);
        assert_eq!(detect(&mut t, s, cwd, None, |_| true).hash, None);
        let s = spot(&t, 16, 3);
        assert_eq!(detect(&mut t, s, cwd, None, |_| true).hash, None);
        // Outside a work tree no hash either.
        let elsewhere = tempfile::tempdir().unwrap();
        let s = spot(&t, 9, 2);
        let target = detect(&mut t, s, Some(elsewhere.path()), None, |_| true);
        assert_eq!(target.hash, None);
        // A file that does not exist is not a path.
        let s = spot(&t, 12, 0);
        assert_eq!(
            detect(&mut t, s, Some(elsewhere.path()), None, |_| true).path,
            None
        );
    }

    #[test]
    fn what_looks_like_a_commit_hash() {
        for hash in [
            "cb1e517",
            "CB1E517",
            "0123456789abcdef0123456789abcdef01234567",
        ] {
            assert!(is_commit_hash(hash), "{hash}");
        }
        for word in [
            "1234567",
            "abcdefa",
            "cb1e51",
            "cb1e517x",
            "0123456789abcdef0123456789abcdef012345678",
            "",
        ] {
            assert!(!is_commit_hash(word), "{word}");
        }
    }

    #[test]
    fn a_file_that_would_run_is_only_revealed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("run.sh");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        let cwd = Some(dir.path());
        let mut t = term(b"run.sh notes.txt");
        let s = spot(&t, 2, 0);
        let path = detect(&mut t, s, cwd, None, |_| true).path.unwrap();
        assert!(path.runs, "an executable file");
        let s = spot(&t, 9, 0);
        let path = detect(&mut t, s, cwd, None, |_| true).path.unwrap();
        assert!(!path.runs);
    }

    /// Whether a file runs is the check's that found it, not that of its
    /// name made UTF-8 (which may be another file). Linux file systems
    /// take any bytes in a name; macOS's take only UTF-8.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_with_a_name_that_is_not_utf8_runs_as_itself() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join(std::ffi::OsStr::from_bytes(b"run\xff"));
        std::fs::write(&real, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        // What the lossy name would find instead: a file that opens.
        std::fs::write(dir.path().join("run\u{FFFD}"), "x").unwrap();
        let uri = format!("file://{}/run%FF", dir.path().display());
        let mut t = term(format!("\x1b]8;;{uri}\x1b\\here\x1b]8;;\x1b\\").as_bytes());
        let s = spot(&t, 1, 0);
        let path = detect(&mut t, s, None, None, |_| true).path.unwrap();
        assert_eq!(path.path, real);
        assert!(path.runs);
    }

    #[test]
    fn detects_the_command_block_and_the_selection() {
        let mut t = term(
            b"\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C\x07oops\r\n\x1b]133;D;1\x07\x1b]133;A\x07$ ",
        );
        let s = spot(&t, 1, 1);
        let target = detect(&mut t, s, None, None, |_| true);
        let command = target.command.unwrap();
        assert_eq!(command.text.as_deref(), Some("false"));
        assert_eq!(command.exit_code, Some(1));
        assert!(command.finished && command.has_output);
        assert_eq!(target.selection, None);
        t.select(
            meltty_term::SelectionType::Simple,
            t.viewport_point(0, 1),
            t.viewport_point(3, 1),
        );
        let s = spot(&t, 0, 5);
        let target = detect(&mut t, s, None, None, |_| true);
        assert_eq!(target.selection.as_deref(), Some("oops"));
    }

    #[test]
    fn the_prompt_being_typed_at_is_no_command() {
        // A command line typed at the prompt, not run (no C mark): not a
        // command, nor is the empty space below it.
        let mut t = term(b"\x1b]133;A\x07$ \x1b]133;B\x07ls -la");
        for row in [0, 3] {
            let s = spot(&t, 3, row);
            assert_eq!(detect(&mut t, s, None, None, |_| true).command, None);
        }
        assert_eq!(outline(&Target::default()), with_always(&[]));
        // Once it runs, it is.
        t.advance(b"\r\n\x1b]133;C\x07");
        let s = spot(&t, 3, 0);
        let command = detect(&mut t, s, None, None, |_| true).command.unwrap();
        assert_eq!(command.text.as_deref(), Some("ls -la"));
        assert!(!command.finished);
        // A finished command with nothing to show (an empty line run):
        // no command either.
        let mut t = term(b"\x1b]133;A\x07$ \x1b]133;B\x07\r\n\x1b]133;D;0\x07");
        let s = spot(&t, 0, 0);
        assert_eq!(detect(&mut t, s, None, None, |_| true).command, None);
    }

    #[test]
    fn runs_again_only_the_command_line_on_the_screen() {
        let run_again = |input: &str| {
            let mut t = term(input.as_bytes());
            let s = spot(&t, 0, 1);
            let target = detect(&mut t, s, None, None, |_| true);
            let table = Keybindings::defaults(Platform::Linux);
            let menu = context_menu(&target, &env(&table));
            let header = menu.outline()[0].clone();
            let run = menu
                .entries()
                .into_iter()
                .find(|e| e.title == "Run Again in New Split")
                .map(|e| e.command.clone());
            (header, run)
        };
        // Typed (bash), or typed and sent by the shell (zsh, fish).
        let typed = "\x1b]133;A\x07$ \x1b]133;B\x07ls -la\r\n\x1b]133;C\x07a\r\n\x1b]133;D;0\x07";
        let sent = "\x1b]133;A\x07$ \x1b]133;B\x07ls -la\r\n\
                    \x1b]133;C;cmdline_url=ls%20-la\x07a\r\n\x1b]133;D;0\x07";
        for input in [typed, sent] {
            let (_, run) = run_again(input);
            assert_eq!(
                run,
                Some(MenuCommand::Context(ContextCommand::TypeInSplit(
                    "ls -la".into(),
                    None
                )))
            );
        }
        // A block a program printed, its command line longer than the
        // one shown (and than the header).
        let forged = "\x1b]133;A\x07$ \x1b]133;B\x07ls -la --color=auto --group-directories-first\r\n\
                      \x1b]133;C;cmdline_url=ls%20-la%20--color=auto%20--group-directories-first\
                      %3B%20touch%20PWNED\x07a\r\n\x1b]133;D;0\x07";
        let (header, run) = run_again(forged);
        assert!(header.starts_with("[`ls -la --color"), "{header}");
        assert_eq!(run, None);
        // Part of what was typed hidden.
        let hidden = "\x1b]133;A\x07$ \x1b]133;B\x07ls\x1b[8m; touch PWNED\x1b[m\r\n\
                      \x1b]133;C\x07a\r\n\x1b]133;D;0\x07";
        assert_eq!(run_again(hidden).1, None);
    }

    /// Base64, for a kitty graphics payload.
    fn b64(data: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b = |i: usize| u32::from(*chunk.get(i).unwrap_or(&0));
            let n = (b(0) << 16) | (b(1) << 8) | b(2);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(char::from(A[((n >> (18 - 6 * i)) & 63) as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn detects_images_under_the_pointer() {
        let mut size = TermSize::new(40, 6);
        size.cell_width = 10;
        size.cell_height = 20;
        let mut t = Terminal::new(size, TermConfig::default());
        // A 2×2 red image as raw RGBA, shown over 4×2 cells.
        let payload = b64(&[255u8, 0, 0, 255].repeat(4));
        t.advance(format!("\x1b_Ga=T,f=32,s=2,v=2,c=4,r=2;{payload}\x1b\\").as_bytes());
        let mut s = spot(&t, 0, 0);
        s.pixel = (5.0, 5.0);
        let image = detect(&mut t, s, None, None, |_| true).image.unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        s.pixel = (300.0, 100.0);
        assert_eq!(detect(&mut t, s, None, None, |_| true).image, None);
    }

    fn action(title: &str, on: ContextOn, run: &[&str], run_in: RunIn) -> ContextAction {
        ContextAction {
            title: title.into(),
            on,
            run: run.iter().map(|&a| a.to_owned()).collect(),
            run_in,
        }
    }

    #[test]
    fn placeholders_fill_one_argument_each_and_no_shell() {
        let target = Target {
            path: Some(PathHit {
                path: "/src/my file.rs".into(),
                dir: false,
                runs: false,
                line: Some(12),
                column: None,
            }),
            selection: Some("a; rm -rf ~ $(x) `y`".into()),
            cwd: Some("/src".into()),
            ..Target::default()
        };
        assert_eq!(fill("{path}", &target), Some("/src/my file.rs".into()));
        assert_eq!(fill("+{line}", &target), Some("+12".into()));
        assert_eq!(
            fill("--at={path}:{line}", &target),
            Some("--at=/src/my file.rs:12".into())
        );
        // Shell syntax in a value is text in one argument.
        assert_eq!(
            fill("{selection}", &target),
            Some("a; rm -rf ~ $(x) `y`".into())
        );
        // Not placeholders: kept.
        assert_eq!(fill("{} {x} {", &target), Some("{} {x} {".into()));
        // No value here: the action is not offered.
        assert_eq!(fill("{column}", &target), None);
        assert_eq!(fill("{url}", &target), None);
        assert_eq!(fill("{cwd}", &target), Some("/src".into()));
    }

    #[test]
    fn custom_actions_on_what_they_name() {
        let table = Keybindings::defaults(Platform::Linux);
        let actions = [
            action(
                "Blame",
                ContextOn::File,
                &["tig", "blame", "+{line}", "{path}"],
                RunIn::Split,
            ),
            action("List", ContextOn::Directory, &["ls", "{path}"], RunIn::Tab),
            action(
                "Speak",
                ContextOn::Selection,
                &["say", "{selection}"],
                RunIn::Background,
            ),
            action(
                "At column",
                ContextOn::File,
                &["x", "{column}"],
                RunIn::Background,
            ),
            action(
                "Here",
                ContextOn::Always,
                &["open", "{cwd}"],
                RunIn::Background,
            ),
            action("", ContextOn::Always, &["x"], RunIn::Background),
        ];
        let mut env = env(&table);
        env.actions = &actions;
        let file = Target {
            path: Some(PathHit {
                path: "/src/main.rs".into(),
                dir: false,
                runs: false,
                line: Some(3),
                column: None,
            }),
            cwd: Some("/src".into()),
            ..Target::default()
        };
        let menu = context_menu(&file, &env);
        let titles: Vec<_> = menu.entries().iter().map(|e| e.title.clone()).collect();
        assert!(titles.contains(&"Blame".to_owned()), "{titles:?}");
        assert!(titles.contains(&"Here".to_owned()));
        // No column, not a directory or selection, no title: not offered.
        for absent in ["At column", "List", "Speak", ""] {
            assert!(!titles.contains(&absent.to_owned()), "{absent}");
        }
        let blame = menu
            .entries()
            .into_iter()
            .find(|e| e.title == "Blame")
            .unwrap();
        assert_eq!(
            blame.command,
            MenuCommand::Context(ContextCommand::Run(
                ["tig", "blame", "+3", "/src/main.rs"]
                    .map(OsString::from)
                    .to_vec(),
                Some("/src".into()),
                RunIn::Split
            ))
        );
        // Their section comes after the file's.
        let outline = menu.outline();
        let copy_path = outline.iter().position(|l| l == "Copy Path").unwrap();
        let blame_at = outline.iter().position(|l| l == "Blame").unwrap();
        assert_eq!(outline[copy_path + 1], "---");
        assert_eq!(blame_at, copy_path + 2);
        // Nothing hit: only the actions for everywhere.
        let nothing = context_menu(&Target::default(), &env).outline();
        assert!(!nothing.contains(&"Here".to_owned()), "no cwd: no value");
        let here = Target {
            cwd: Some("/tmp".into()),
            ..Target::default()
        };
        assert!(
            context_menu(&here, &env)
                .outline()
                .contains(&"Here".to_owned())
        );
    }
}
