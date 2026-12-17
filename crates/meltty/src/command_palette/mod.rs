//! The command palette (`command_palette`), like Zed's and VS Code's:
//! the actions and the window's tabs in a list a query filters, run with
//! Enter as if their keys were pressed. This is its state without the
//! window: keys go in, a [`PaletteKey`] comes out, and
//! [`CommandPalette::view`] is what to draw.
//!
//! The same box picks a theme (`select_theme`, [`CommandPalette::themes`]):
//! the built-in themes under a Light and a Dark header, each with its
//! colours, the theme in effect chosen at first. That one is never
//! previewed or written ([`CommandPalette::chosen_theme`]): choosing it
//! shows the configuration as it is, and Enter on it only closes the
//! list.
//!
//! It also picks a colour for the focused pane (`pane_color`,
//! [`CommandPalette::colors`]): a short list in a fixed order, each with
//! a chip of its colour, the pane's colour chosen at first.
//!
//! The window builds the [`Entry`]s when the palette opens: each action's
//! title, the keys bound to it (as chips) and the tabs to go to. The
//! query is matched fuzzily ([`fuzzy`]) against each entry's title, each
//! of its search keywords and its config name, one at a time (the
//! letters of a match never run from one into the next); a query of
//! several words also matches when each word is found in one of them
//! ("split vertical"). The best matches come first, their characters in
//! the title marked. With an empty query the recently run commands come
//! first, most recent on top, then the rest alphabetically.
//!
//! The query is the settings window's [`TextField`] (copy, cut and paste
//! with the platform's keys); the list moves with up and down (`ctrl+p`,
//! `ctrl+n`), page up and down, home and end, and the mouse. Nothing
//! typed here ever reaches a pane.

use std::ops::Range;

use meltty_config::layouts::MAX_LAYOUT_NAME;
use meltty_config::{Action, Appearance, Keybindings, Platform, Rgb, ThemeSetting};
use meltty_input::{Key, KeyCombo, KeyEvent, KeyState, Modifiers, NamedKey};
use meltty_mux::TabId;

use crate::settings::text_field::{ClipboardAccess, FieldKey, TextField};
use crate::tabs::title::{key_name, modifier_names};
use fuzzy::Matcher;

pub mod fuzzy;
pub mod layout;
pub mod recent;

/// Longest tab title in a "Go to Tab" entry, in characters.
const MAX_TAB_TITLE: usize = 200;

/// Shown in the empty query field.
pub const PLACEHOLDER: &str = "Run a command…";

/// Shown instead of rows when nothing matches.
pub const NO_MATCHES: &str = "No matching commands";

/// The query field's placeholder while picking a theme.
pub const THEME_PLACEHOLDER: &str = "Select a theme…";

/// Shown instead of themes when none matches.
pub const NO_THEMES: &str = "No matching themes";

/// The query field's placeholder while picking a pane's colour.
pub const COLOR_PLACEHOLDER: &str = "Pick a colour for the pane, or type #rrggbb…";

/// Shown instead of colours when none matches.
pub const NO_COLORS: &str = "No matching colours";

/// The query field's placeholder while picking a layout to open.
pub const LAYOUT_PLACEHOLDER: &str = "Open a layout…";

/// Shown instead of layouts when none matches.
pub const NO_LAYOUTS: &str = "No matching layouts";

/// Shown instead of layouts when the config file has none.
pub const NO_LAYOUTS_AT_ALL: &str = "No layouts yet: [layouts.NAME] in the config file";

/// The query field's placeholder while naming a layout to save.
pub const SAVE_LAYOUT_PLACEHOLDER: &str = "Name the layout to save…";

/// The status asking for a second Enter to save over a layout.
pub const REPLACE_LAYOUT: &str = "Enter again to replace it";

/// Shown instead of rows while the name is empty and there are no
/// layouts to replace.
pub const NO_LAYOUT_NAME: &str = "Type a name for the layout";

/// How much less a match in an entry's keywords scores than one in its
/// title, and one in its config name.
const KEYWORD_PENALTY: i32 = 20;
const NAME_PENALTY: i32 = 8;

/// Most words of a query matched one by one; a query of more words only
/// matches as a whole.
const MAX_WORDS: usize = 8;

/// What an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Run a keybinding action, as its keys would.
    Action(Action),
    /// Go to a tab of the window.
    Tab(TabId),
    /// Make this theme (a built-in theme's or a theme file's name) the
    /// one in effect.
    Theme(String),
    /// Give the pane the palette opened on this colour (`None`: its
    /// own colour goes).
    PaneColor(Option<Rgb>),
    /// Open the windows of the named layout.
    OpenLayout(String),
    /// Save the window as the named layout.
    SaveLayout(String),
}

/// The header a theme is listed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    /// Light themes.
    Light,
    /// Dark themes.
    Dark,
}

impl Section {
    /// The header's text.
    pub fn title(self) -> &'static str {
        match self {
            Section::Light => "Light",
            Section::Dark => "Dark",
        }
    }
}

/// A command in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What it does.
    pub command: Command,
    /// Its title.
    pub title: String,
    /// The keys that run it, one chip each (`⇧`, `⌘`, `D`), or none.
    pub keys: Vec<String>,
    /// A theme's colours, drawn at the right: background, foreground,
    /// then red, green, yellow, blue, magenta and cyan.
    pub swatch: Option<[Rgb; 8]>,
    /// A colour to pick, drawn at the right as a chip.
    pub color: Option<Rgb>,
    /// The header it is listed under, if the list has headers.
    pub section: Option<Section>,
    /// Search words besides the title, each matched on its own: an
    /// action's keywords, a theme's family and appearance.
    keywords: Vec<String>,
    /// The action's config name, also matched (empty for tabs).
    name: &'static str,
}

impl Entry {
    /// `action` under its title, run by `keys`.
    pub fn action(action: Action, keys: Vec<String>) -> Entry {
        Entry {
            name: action.name(),
            title: action.title().to_owned(),
            keywords: action.keywords().iter().map(|&k| k.to_owned()).collect(),
            command: Command::Action(action),
            keys,
            swatch: None,
            color: None,
            section: None,
        }
    }

    /// Going to the tab `tab`, titled `title`, which `keys` go to.
    pub fn tab(tab: TabId, title: &str, keys: Vec<String>) -> Entry {
        let mut full = String::from("Go to Tab: ");
        full.extend(
            title
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_TAB_TITLE),
        );
        Entry {
            command: Command::Tab(tab),
            title: full,
            keys,
            swatch: None,
            color: None,
            section: None,
            keywords: Vec::new(),
            name: "",
        }
    }

    /// The theme `name` of `family` (empty for theme files), under
    /// `section`, in `colors` (see [`Entry::swatch`]).
    pub fn theme(name: &str, family: &str, section: Section, colors: [Rgb; 8]) -> Entry {
        let keywords = [family, section.title()]
            .into_iter()
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect();
        Entry {
            command: Command::Theme(name.to_owned()),
            title: name.to_owned(),
            keys: Vec::new(),
            swatch: Some(colors),
            color: None,
            section: Some(section),
            keywords,
            name: "",
        }
    }

    /// Giving the pane `color` (`None`: no colour of its own), titled
    /// `title`.
    pub fn color(title: &str, color: Option<Rgb>) -> Entry {
        Entry {
            command: Command::PaneColor(color),
            title: title.to_owned(),
            keys: Vec::new(),
            swatch: None,
            color,
            section: None,
            keywords: color.map(|c| c.to_string()).into_iter().collect(),
            name: "",
        }
    }

    /// Opening the layout `name`, also found by the names of its tabs
    /// (`tabs`).
    pub fn layout(name: &str, tabs: Vec<String>) -> Entry {
        Entry {
            command: Command::OpenLayout(name.to_owned()),
            title: name.to_owned(),
            keys: Vec::new(),
            swatch: None,
            color: None,
            section: None,
            keywords: tabs,
            name: "",
        }
    }

    /// Saving the window over the layout `name`.
    pub fn saved_layout(name: &str) -> Entry {
        Entry {
            command: Command::SaveLayout(name.to_owned()),
            title: name.to_owned(),
            keys: Vec::new(),
            swatch: None,
            color: None,
            section: None,
            keywords: Vec::new(),
            name: "",
        }
    }

    /// The config name of the entry's action, if it runs one.
    pub fn name(&self) -> Option<&'static str> {
        (!self.name.is_empty()).then_some(self.name)
    }
}

/// The chips that show `combo` on `platform`: one per modifier, then
/// the key (`⇧` `⌘` `D` on macOS, `Ctrl` `Shift` `E` elsewhere).
pub fn key_chips(combo: &KeyCombo, platform: Platform) -> Vec<String> {
    modifier_names(combo.mods, platform)
        .map(str::to_owned)
        .chain([key_name(combo.key, platform)])
        .collect()
}

/// The combo bound to `action` that the palette shows: on macOS one
/// with Command if there is one (as menus show them), then the one with
/// the fewest modifiers. `None` when nothing is bound to it.
pub fn shown_shortcut(
    keybindings: &Keybindings,
    action: &Action,
    platform: Platform,
) -> Option<KeyCombo> {
    let mac = platform == Platform::MacOs;
    keybindings.combos_for(action).min_by_key(|c| {
        let command = c.mods.contains(Modifiers::SUPER);
        (mac && !command, c.mods.bits().count_ones())
    })
}

/// The chips of [`shown_shortcut`], none when nothing is bound.
pub fn shortcut_chips(
    keybindings: &Keybindings,
    action: &Action,
    platform: Platform,
) -> Vec<String> {
    shown_shortcut(keybindings, action, platform)
        .map(|combo| key_chips(&combo, platform))
        .unwrap_or_default()
}

/// What the window is like when the palette opens: enough to leave out
/// the commands that could do nothing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Situation {
    /// Panes in the active tab.
    pub panes: usize,
    /// Tabs in the window.
    pub tabs: usize,
    /// Terminal windows open, this one included.
    pub windows: usize,
    /// The active tab, counting from 0.
    pub active_tab: usize,
    /// A pane or tab closed recently can come back (`undo_close`).
    pub can_undo_close: bool,
    /// The focused pane has a selection to copy.
    pub has_selection: bool,
    /// The paste history has something in it.
    pub paste_history: bool,
    /// There is a search to go on with: the focused pane's search bar is
    /// open, or a query was searched for before (`find_next` opens the
    /// bar with it).
    pub search: bool,
    /// A shell prompt (or a mark) above the top of the focused pane's
    /// view, for `jump_to_previous_prompt`.
    pub prompt_above: bool,
    /// One below it, for `jump_to_next_prompt`.
    pub prompt_below: bool,
    /// The focused pane's last command has output to select (OSC 133
    /// marks).
    pub last_output: bool,
    /// The window's font size, points.
    pub font_size: f32,
    /// The configured font size, points.
    pub configured_font_size: f32,
    /// The smallest and largest font sizes there are, points.
    pub font_sizes: (f32, f32),
    /// macOS (Hide, Hide Others and secure keyboard entry exist there;
    /// the primary selection is the clipboard).
    pub mac: bool,
}

/// Whether `action` could do anything in `s`: false for moving between
/// panes or tabs when there is one, undo close with nothing closed, copy
/// with nothing selected, the paste history when it is empty, find next
/// with nothing to search for, prompt jumps without prompts that way,
/// font sizes already reached, the palette itself and what the platform
/// does not have.
pub fn is_useful(action: &Action, s: &Situation) -> bool {
    use Action as A;
    let panes = s.panes > 1;
    let tabs = s.tabs > 1;
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    match action {
        A::FocusPaneLeft
        | A::FocusPaneRight
        | A::FocusPaneUp
        | A::FocusPaneDown
        | A::NextPane
        | A::PreviousPane
        | A::ResizePaneLeft
        | A::ResizePaneRight
        | A::ResizePaneUp
        | A::ResizePaneDown
        | A::ToggleZoom
        | A::EqualizePanes
        | A::SwapPaneLeft
        | A::SwapPaneRight
        | A::SwapPaneUp
        | A::SwapPaneDown
        | A::RotatePanes
        | A::RotatePanesBack
        | A::MovePaneToNewTab
        | A::ToggleBroadcastInput => panes,
        A::NextTab | A::PreviousTab | A::CloseOtherTabs | A::MoveTabToNewWindow => tabs,
        A::MovePaneToNewWindow => panes || tabs,
        A::SwapPaneWith | A::MovePaneTo => panes || tabs || s.windows > 1,
        A::MoveTabLeft => tabs && s.active_tab > 0,
        A::MoveTabRight => tabs && s.active_tab + 1 < s.tabs,
        A::GotoTab(n) => tabs && usize::from(*n) != s.active_tab + 1,
        A::UndoClose => s.can_undo_close,
        A::Copy | A::CopyWithColors | A::UseSelectionForFind => s.has_selection,
        A::PasteHistory | A::ClearPasteHistory => s.paste_history,
        // With a selection, find_next searches for it.
        A::FindNext | A::FindPrevious => s.search || s.has_selection,
        A::JumpToPreviousPrompt => s.prompt_above,
        A::JumpToNextPrompt => s.prompt_below,
        A::SelectLastCommandOutput => s.last_output,
        A::IncreaseFontSize => s.font_size < s.font_sizes.1 - 0.01,
        A::DecreaseFontSize => s.font_size > s.font_sizes.0 + 0.01,
        A::ResetFontSize => !near(s.font_size, s.configured_font_size),
        A::Hide | A::HideOthers | A::ToggleSecureInput => s.mac,
        A::PasteSelection => !s.mac,
        A::CommandPalette => false,
        _ => true,
    }
}

/// The key of the config file the palette writes a chosen theme to: the
/// `theme` of one theme, else the theme in effect for the system
/// appearance `system` (`theme.light` or `theme.dark`, which keeps the
/// other appearance's theme and the mode).
pub fn theme_key(setting: &ThemeSetting, system: Appearance) -> &'static str {
    match setting {
        ThemeSetting::Single(_) => "theme",
        ThemeSetting::ByAppearance { .. } => match setting.appearance(system) {
            Appearance::Light => "theme.light",
            Appearance::Dark => "theme.dark",
        },
    }
}

/// What the palette made of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteKey {
    /// Something changed: draw again.
    Redraw,
    /// Nothing to do, but the key belongs to the palette.
    Swallowed,
    /// Close the palette.
    Close,
    /// Close the palette and run this.
    Run(Command),
    /// Not a key the palette or its query uses (a combo, a function key;
    /// on Linux any key with Alt): a keybinding may use it, the pane must
    /// not get it.
    Bindings,
}

/// An entry the query matches.
#[derive(Debug, Clone)]
struct Match {
    entry: usize,
    score: i32,
    /// Its marked title characters, in [`CommandPalette::marks`].
    marks: Range<usize>,
}

/// A line of the list: a header, or a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Header(Section),
    /// The match at this index of [`CommandPalette::matches`].
    Item(usize),
    /// Saving under the name typed ([`Mode::SaveLayout`]), or giving
    /// the colour typed as `#rrggbb` ([`Mode::Colors`]).
    New,
}

/// What the palette lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Commands to run.
    Commands,
    /// Themes, under a Light and a Dark header.
    Themes,
    /// Colours for a pane, in the order given.
    Colors,
    /// Named layouts to open, in the order given.
    Layouts,
    /// A name to save the window as a layout under: the query, or a
    /// layout to replace.
    SaveLayout,
}

/// A row as drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowView<'a> {
    /// The title.
    pub title: &'a str,
    /// The indexes of the title's characters the query matched.
    pub marks: &'a [usize],
    /// Key chips, at the right.
    pub keys: &'a [String],
    /// A theme's colours, at the right.
    pub swatch: Option<&'a [Rgb; 8]>,
    /// A colour's chip, at the right.
    pub color: Option<Rgb>,
    /// A header over the rows under it, not a command.
    pub header: bool,
}

/// A toggle at the right of the query field, lit when on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldChip {
    /// What it says.
    pub label: &'static str,
    /// Lit.
    pub on: bool,
}

/// The palette as drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteView<'a> {
    /// The query.
    pub query: &'a str,
    /// The caret, a byte offset into the query.
    pub cursor: usize,
    /// The selected part of the query.
    pub selection: Option<Range<usize>>,
    /// Text an input method is composing at the caret.
    pub preedit: Option<&'a str>,
    /// Shown in the empty query field.
    pub placeholder: &'static str,
    /// Shown instead of rows when nothing matches.
    pub no_matches: &'static str,
    /// The rows shown.
    pub rows: Vec<RowView<'a>>,
    /// The chosen row, among those shown.
    pub selected: Option<usize>,
    /// The row under the pointer, among those shown.
    pub hovered: Option<usize>,
    /// Lines above the rows shown.
    pub first: usize,
    /// Lines in all (matches and headers).
    pub total: usize,
    /// Toggles at the right of the query field (none in the palette).
    pub chips: Vec<FieldChip>,
    /// Dim text left of the chips (empty in the palette).
    pub status: &'a str,
}

/// The palette's state.
#[derive(Debug, Clone)]
pub struct CommandPalette {
    mode: Mode,
    entries: Vec<Entry>,
    /// Each entry's title in lower case, for sorting.
    sort_keys: Vec<String>,
    /// How recently each entry ran: 0 most recently, `usize::MAX` not
    /// recently.
    recency: Vec<usize>,
    query: TextField,
    /// The whole query.
    matcher: Matcher,
    /// Each word of a query of several (up to [`MAX_WORDS`]), else none.
    words: Vec<Matcher>,
    /// The entries the query matches, best first.
    matches: Vec<Match>,
    /// The marked characters of all matches.
    marks: Vec<usize>,
    scratch: Vec<usize>,
    /// The title characters the words of the query matched.
    word_marks: Vec<usize>,
    /// The list: the matches in order, with headers between sections.
    lines: Vec<Line>,
    /// The chosen line (a match, unless there is none).
    selected: usize,
    /// The first line shown.
    first: usize,
    /// How many rows are shown.
    shown: usize,
    /// The line under the pointer (a match).
    hovered: Option<usize>,
    /// macOS key conventions in the query.
    mac: bool,
    /// The entry of the theme in effect, in a theme list.
    in_effect: Option<usize>,
    /// The title of the [`Line::New`] row.
    new_title: String,
    /// The colour the [`Line::New`] row gives, in a colour list.
    new_color: Option<Rgb>,
    /// The layout Enter replaces when pressed again.
    confirm: Option<String>,
    /// What the field's status says.
    status: String,
}

impl CommandPalette {
    /// A palette over `entries`, with the config names of the actions run
    /// recently in `recent` (most recent first). `mac` picks the macOS key
    /// conventions for the query.
    pub fn new(entries: Vec<Entry>, recent: &[String], mac: bool) -> CommandPalette {
        let recency = entries
            .iter()
            .map(|e| {
                e.name()
                    .and_then(|name| recent.iter().position(|r| r == name))
                    .unwrap_or(usize::MAX)
            })
            .collect();
        CommandPalette::with(Mode::Commands, entries, recency, mac)
    }

    /// A theme picker over `entries` ([`Entry::theme`]), listed under
    /// their sections' headers in the order given. The theme in effect
    /// is the first titled `current` (the caller finds it as the config
    /// loader would): it is chosen, and never previewed or written. With
    /// none, nothing is in effect and the first theme is chosen.
    pub fn themes(entries: Vec<Entry>, current: Option<&str>, mac: bool) -> CommandPalette {
        let recency = vec![usize::MAX; entries.len()];
        let mut palette = CommandPalette::with(Mode::Themes, entries, recency, mac);
        palette.in_effect = current.and_then(|c| palette.entries.iter().position(|e| e.title == c));
        let line = palette.lines.iter().position(|line| match *line {
            Line::Item(m) => Some(palette.matches[m].entry) == palette.in_effect,
            Line::Header(_) | Line::New => false,
        });
        if let Some(line) = line {
            // In the middle of the rows, with themes around it.
            palette.selected = line;
            palette.first = line.saturating_sub(palette.shown / 2);
            palette.keep_in_view();
        }
        palette
    }

    /// A colour picker over `entries` ([`Entry::color`]), in the order
    /// given, the one giving `current` chosen (the first if none does).
    pub fn colors(entries: Vec<Entry>, current: Option<Rgb>, mac: bool) -> CommandPalette {
        let recency = vec![usize::MAX; entries.len()];
        let mut palette = CommandPalette::with(Mode::Colors, entries, recency, mac);
        let chosen = Command::PaneColor(current);
        let line = palette.lines.iter().position(|line| match *line {
            Line::Item(m) => palette.entries[palette.matches[m].entry].command == chosen,
            Line::Header(_) | Line::New => false,
        });
        if let Some(line) = line {
            palette.selected = line;
            palette.keep_in_view();
        }
        palette
    }

    /// A list of the named layouts to open ([`Entry::layout`]), in the
    /// order given.
    pub fn layouts(entries: Vec<Entry>, mac: bool) -> CommandPalette {
        let recency = vec![usize::MAX; entries.len()];
        CommandPalette::with(Mode::Layouts, entries, recency, mac)
    }

    /// A field to name the layout the window is saved as, listing the
    /// layouts `existing` (in that order) to replace one. Saving over
    /// one takes a second Enter.
    pub fn save_layout(existing: &[String], mac: bool) -> CommandPalette {
        let entries: Vec<Entry> = existing.iter().map(|n| Entry::saved_layout(n)).collect();
        let recency = vec![usize::MAX; entries.len()];
        CommandPalette::with(Mode::SaveLayout, entries, recency, mac)
    }

    fn with(mode: Mode, entries: Vec<Entry>, recency: Vec<usize>, mac: bool) -> CommandPalette {
        let sort_keys = entries.iter().map(|e| e.title.to_lowercase()).collect();
        let mut palette = CommandPalette {
            mode,
            entries,
            sort_keys,
            recency,
            query: TextField::default(),
            matcher: Matcher::new(),
            words: Vec::new(),
            matches: Vec::new(),
            marks: Vec::new(),
            scratch: Vec::new(),
            word_marks: Vec::new(),
            lines: Vec::new(),
            selected: 0,
            first: 0,
            shown: layout::MAX_ROWS,
            hovered: None,
            mac,
            in_effect: None,
            new_title: String::new(),
            new_color: None,
            confirm: None,
            status: String::new(),
        };
        palette.refilter();
        palette
    }

    /// What the palette lists.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The query.
    pub fn query(&self) -> &str {
        self.query.text()
    }

    /// How many entries match the query.
    pub fn len(&self) -> usize {
        self.matches.len()
    }

    /// Whether nothing matches.
    pub fn is_empty(&self) -> bool {
        self.matches.is_empty()
    }

    /// How many lines the list has: the matches and the headers.
    pub fn lines(&self) -> usize {
        self.lines.len()
    }

    /// The matching entries, in the order listed.
    pub fn matches(&self) -> impl Iterator<Item = &Entry> {
        self.lines.iter().filter_map(|line| match *line {
            Line::Item(m) => Some(&self.entries[self.matches[m].entry]),
            Line::Header(_) | Line::New => None,
        })
    }

    /// The chosen entry, if any matches.
    pub fn selected(&self) -> Option<&Entry> {
        self.entry_at(self.selected)
    }

    /// The theme to show while the theme list is open: the chosen one,
    /// unless it is the theme in effect (which the configuration shows
    /// as it is) or nothing is chosen.
    pub fn chosen_theme(&self) -> Option<&str> {
        let i = self.entry_index(self.selected)?;
        match &self.entries[i].command {
            Command::Theme(name) if Some(i) != self.in_effect => Some(name),
            _ => None,
        }
    }

    /// The index in `entries` of the entry on line `line`, if it is not
    /// a header.
    fn entry_index(&self, line: usize) -> Option<usize> {
        match *self.lines.get(line)? {
            Line::Item(m) => Some(self.matches[m].entry),
            Line::Header(_) | Line::New => None,
        }
    }

    /// Whether line `line` can be chosen: a match, or saving under the
    /// name typed.
    fn is_choice(&self, line: usize) -> bool {
        matches!(self.lines.get(line), Some(Line::Item(_) | Line::New))
    }

    /// What choosing the chosen entry does: run it, or only close the
    /// list for the theme in effect (there is nothing to write). Saving
    /// over a layout takes a second Enter; a name that cannot name one
    /// says why.
    fn run_selected(&mut self) -> PaletteKey {
        if self.lines.get(self.selected) == Some(&Line::New) {
            if self.mode == Mode::Colors {
                return PaletteKey::Run(Command::PaneColor(self.new_color));
            }
            let name = self.query.text().trim().to_owned();
            return match meltty_config::layouts::check_name(&name) {
                Ok(()) => PaletteKey::Run(Command::SaveLayout(name)),
                Err(_) => {
                    // Short, beside the query: the name is there to see.
                    self.status = match name.chars().count() {
                        n if n > MAX_LAYOUT_NAME => format!("{MAX_LAYOUT_NAME} characters at most"),
                        _ => "One line only".to_owned(),
                    };
                    PaletteKey::Redraw
                }
            };
        }
        match self.entry_index(self.selected) {
            Some(i) if Some(i) == self.in_effect => PaletteKey::Close,
            Some(i) => match &self.entries[i].command {
                Command::SaveLayout(name) if self.confirm.as_ref() != Some(name) => {
                    self.status = REPLACE_LAYOUT.to_owned();
                    self.confirm = Some(name.clone());
                    PaletteKey::Redraw
                }
                command => PaletteKey::Run(command.clone()),
            },
            None => PaletteKey::Swallowed,
        }
    }

    /// The entry on line `line`, if it is not a header.
    fn entry_at(&self, line: usize) -> Option<&Entry> {
        self.entry_index(line).map(|i| &self.entries[i])
    }

    /// Match the entries against the query again and choose the best.
    fn refilter(&mut self) {
        let query = self.query.text();
        self.matcher.set_query(query);
        let words = query.split_whitespace().count();
        let several = (2..=MAX_WORDS).contains(&words);
        self.words
            .resize_with(if several { words } else { 0 }, Matcher::new);
        for (matcher, word) in self.words.iter_mut().zip(query.split_whitespace()) {
            matcher.set_query(word);
        }
        self.matches.clear();
        self.marks.clear();
        for i in 0..self.entries.len() {
            let start = self.marks.len();
            if let Some(score) = self.score(i) {
                self.matches.push(Match {
                    entry: i,
                    score,
                    marks: start..self.marks.len(),
                });
            }
        }
        let (keys, recency) = (&self.sort_keys, &self.recency);
        let alphabetical = |a: &Match, b: &Match| keys[a.entry].cmp(&keys[b.entry]);
        match (self.mode, self.matcher.is_empty()) {
            (Mode::Commands, true) => self.matches.sort_by(|a, b| {
                recency[a.entry]
                    .cmp(&recency[b.entry])
                    .then_with(|| alphabetical(a, b))
            }),
            (Mode::Commands, false) => self.matches.sort_by(|a, b| {
                b.score
                    .cmp(&a.score)
                    .then_with(|| recency[a.entry].cmp(&recency[b.entry]))
                    .then_with(|| keys[a.entry].len().cmp(&keys[b.entry].len()))
                    .then_with(|| alphabetical(a, b))
            }),
            // Colours and layouts stay in the order given, the best
            // match first.
            (Mode::Colors | Mode::Layouts | Mode::SaveLayout, empty) => {
                self.matches.sort_by(|a, b| {
                    let by_score = if empty {
                        std::cmp::Ordering::Equal
                    } else {
                        b.score.cmp(&a.score)
                    };
                    by_score.then_with(|| a.entry.cmp(&b.entry))
                })
            }
            // Themes stay in their sections, in the order given; a query
            // puts the best first in each (the shorter of equals: "nord"
            // finds Nord before Nordfox), and the section of the best
            // match first.
            (Mode::Themes, empty) => {
                let entries = &self.entries;
                let section = |m: &Match| entries[m.entry].section;
                let best = |s: Option<Section>| {
                    self.matches
                        .iter()
                        .filter(|m| section(m) == s)
                        .map(|m| m.score)
                        .max()
                        .unwrap_or(i32::MIN)
                };
                let (light, dark) = (best(Some(Section::Light)), best(Some(Section::Dark)));
                let dark_first = !empty && dark > light;
                let rank = |m: &Match| (section(m) == Some(Section::Light)) == dark_first;
                self.matches.sort_by(|a, b| {
                    let by_score = |a: &Match, b: &Match| {
                        if empty {
                            std::cmp::Ordering::Equal
                        } else {
                            b.score
                                .cmp(&a.score)
                                .then_with(|| keys[a.entry].len().cmp(&keys[b.entry].len()))
                        }
                    };
                    rank(a)
                        .cmp(&rank(b))
                        .then_with(|| by_score(a, b))
                        .then_with(|| a.entry.cmp(&b.entry))
                });
            }
        }
        self.lines.clear();
        let mut section = None;
        for (i, m) in self.matches.iter().enumerate() {
            let s = self.entries[m.entry].section;
            if s != section
                && let Some(s) = s
            {
                self.lines.push(Line::Header(s));
            }
            section = s;
            self.lines.push(Line::Item(i));
        }
        // Saving under a name typed that no layout has yet comes first.
        self.confirm = None;
        self.status.clear();
        let name = self.query.text().trim();
        if self.mode == Mode::SaveLayout
            && !name.is_empty()
            && !self.entries.iter().any(|e| e.title == name)
        {
            self.new_title = format!("Save as “{name}”");
            self.lines.insert(0, Line::New);
        }
        // A colour typed as hex that the list does not have comes first.
        self.new_color = None;
        if self.mode == Mode::Colors
            && let Ok(rgb) = name.parse::<Rgb>()
            && !self.entries.iter().any(|e| e.color == Some(rgb))
        {
            self.new_color = Some(rgb);
            self.new_title = format!("Custom {rgb}");
            self.lines.insert(0, Line::New);
        }
        self.first = 0;
        self.hovered = None;
        self.selected = self.item_from(0, true).unwrap_or(0);
        self.keep_in_view();
    }

    /// The best score of entry `i`, with the title characters to mark
    /// appended to `marks`. The query is matched against the title, each
    /// keyword and the name on its own, so its letters never run from one
    /// into the next; a match outside the title scores less. A query of
    /// several words also matches word by word, each word in the field
    /// that suits it best ("split vertical": the title, then a keyword).
    /// The marks are those of the whole query in the title, else those of
    /// the words found there.
    fn score(&mut self, i: usize) -> Option<i32> {
        let entry = &self.entries[i];
        let mut best = self.matcher.score(&entry.title, &mut self.scratch);
        let title_matched = best.is_some();
        if title_matched {
            self.marks.extend_from_slice(&self.scratch);
        }
        // The keywords as if they followed the title, the name alone.
        let others = entry
            .keywords
            .iter()
            .map(|k| (k.as_str(), true, KEYWORD_PENALTY))
            .chain((!entry.name.is_empty()).then_some((entry.name, false, NAME_PENALTY)));
        let field_score = |m: &mut Matcher, field: &str, inner: bool, scratch: &mut Vec<usize>| {
            if inner {
                m.score_inner(field, scratch)
            } else {
                m.score(field, scratch)
            }
        };
        for (field, inner, penalty) in others.clone() {
            if let Some(s) = field_score(&mut self.matcher, field, inner, &mut self.scratch) {
                best = best.max(Some(s - penalty));
            }
        }
        if self.words.is_empty() {
            return best;
        }
        self.word_marks.clear();
        let mut total = Some(0);
        for word in &mut self.words {
            let mut word_best = word.score(&entry.title, &mut self.scratch);
            if word_best.is_some() {
                self.word_marks.extend_from_slice(&self.scratch);
            }
            for (field, inner, penalty) in others.clone() {
                if let Some(s) = field_score(word, field, inner, &mut self.scratch) {
                    word_best = word_best.max(Some(s - penalty));
                }
            }
            total = total.zip(word_best).map(|(t, w)| t + w);
            if total.is_none() {
                break;
            }
        }
        if total.is_some() && !title_matched {
            self.word_marks.sort_unstable();
            self.word_marks.dedup();
            self.marks.extend_from_slice(&self.word_marks);
        }
        best.max(total)
    }

    /// Handle a key; `raw` are the modifiers held. Copying, cutting and
    /// pasting in the query use `clipboard`.
    pub fn key(
        &mut self,
        key: &KeyEvent,
        raw: Modifiers,
        clipboard: &mut dyn ClipboardAccess,
    ) -> PaletteKey {
        if key.state == KeyState::Release {
            return PaletteKey::Swallowed;
        }
        let raw = raw.bindable();
        let plain = raw - Modifiers::SHIFT;
        let ctrl = raw == Modifiers::CTRL;
        let last = self.lines.len().saturating_sub(1);
        let page = self.shown.max(1);
        let to_top = (self.mac && raw == Modifiers::SUPER) || ctrl;
        let at = self.selected;
        let (to, down) = match key.key {
            Key::Named(NamedKey::Escape) => return PaletteKey::Close,
            Key::Char('c' | 'g') if ctrl => return PaletteKey::Close,
            Key::Named(NamedKey::Enter) if plain.is_empty() => return self.run_selected(),
            Key::Named(NamedKey::ArrowUp) if plain.is_empty() => (at.saturating_sub(1), false),
            Key::Named(NamedKey::ArrowDown) if plain.is_empty() => ((at + 1).min(last), true),
            Key::Char('p') if ctrl => (at.saturating_sub(1), false),
            Key::Char('n') if ctrl => ((at + 1).min(last), true),
            Key::Named(NamedKey::PageUp) if plain.is_empty() => (at.saturating_sub(page), false),
            Key::Named(NamedKey::PageDown) if plain.is_empty() => ((at + page).min(last), true),
            Key::Named(NamedKey::Home) if raw.is_empty() => (0, true),
            Key::Named(NamedKey::End) if raw.is_empty() => (last, false),
            Key::Named(NamedKey::ArrowUp | NamedKey::Home) if to_top => (0, true),
            Key::Named(NamedKey::ArrowDown | NamedKey::End) if to_top => (last, false),
            // Alt makes shortcuts on Linux, never text (programs get ESC
            // and the key): alt+1 goes to a tab, as it does in a pane.
            _ if !self.mac && raw.contains(Modifiers::ALT) => return PaletteKey::Bindings,
            _ => {
                // With every modifier held: Option moves by words even
                // where it composes characters.
                let mut held = key.clone();
                held.mods = raw;
                return match self.query.key(&held, self.mac, clipboard) {
                    FieldKey::Edited => {
                        self.refilter();
                        PaletteKey::Redraw
                    }
                    FieldKey::Moved => PaletteKey::Redraw,
                    // Enter and Escape are the palette's, above.
                    FieldKey::Submit | FieldKey::Cancel => PaletteKey::Swallowed,
                    // Combos and keys like F11: as in a pane.
                    FieldKey::NotMine => PaletteKey::Bindings,
                };
            }
        };
        // Headers are passed over, in the direction moved.
        let to = self
            .item_from(to, down)
            .or_else(|| self.item_from(to, !down))
            .unwrap_or(at);
        self.select(to);
        PaletteKey::Redraw
    }

    /// The first match at or after line `line` (`down`), or at or before
    /// it.
    fn item_from(&self, line: usize, down: bool) -> Option<usize> {
        let is_item = |&i: &usize| self.is_choice(i);
        if down {
            (line..self.lines.len()).find(is_item)
        } else {
            (0..=line.min(self.lines.len().checked_sub(1)?))
                .rev()
                .find(is_item)
        }
    }

    /// Text an input method committed, or a paste: into the query.
    /// Returns whether it changed.
    pub fn insert(&mut self, text: &str) -> bool {
        let before = (self.query.text().len(), self.query.cursor());
        let replaced = self.query.selection().is_some();
        self.query.insert(text);
        let changed = replaced || before != (self.query.text().len(), self.query.cursor());
        if changed {
            self.refilter();
        }
        changed
    }

    /// Text an input method is composing (`None` when it stops).
    pub fn set_preedit(&mut self, preedit: Option<&str>) {
        self.query.set_preedit(preedit);
    }

    /// Choose line `i`, scrolling it into view.
    fn select(&mut self, i: usize) {
        let i = i.min(self.lines.len().saturating_sub(1));
        if i != self.selected {
            // A layout to replace asks again once it is chosen again.
            self.confirm = None;
            self.status.clear();
        }
        self.selected = i;
        self.keep_in_view();
    }

    /// Scroll the chosen line into view, with the header right above it.
    fn keep_in_view(&mut self) {
        let shown = self.shown.max(1);
        let header_above =
            self.selected > 0 && matches!(self.lines.get(self.selected - 1), Some(Line::Header(_)));
        let top = self.selected - usize::from(header_above);
        if top < self.first {
            self.first = top;
        } else if self.selected >= self.first + shown {
            self.first = self.selected + 1 - shown;
        }
        self.first = self.first.min(self.lines.len().saturating_sub(shown));
    }

    /// How many rows the window shows (from its layout).
    pub fn set_shown(&mut self, rows: usize) {
        if rows != self.shown {
            self.shown = rows;
            self.keep_in_view();
        }
    }

    /// Scroll the rows by `lines` (positive is up), keeping the chosen
    /// row. Returns whether they moved.
    pub fn scroll(&mut self, lines: i32) -> bool {
        let max = self.lines.len().saturating_sub(self.shown.max(1));
        let first = if lines > 0 {
            self.first.saturating_sub(lines.unsigned_abs() as usize)
        } else {
            (self.first + lines.unsigned_abs() as usize).min(max)
        };
        let moved = first != self.first;
        self.first = first;
        moved
    }

    /// The pointer is over shown row `row` (`None`: over no row). Returns
    /// whether that changed what is drawn.
    pub fn hover(&mut self, row: Option<usize>) -> bool {
        let hovered = row
            .filter(|&r| r < self.shown)
            .map(|r| self.first + r)
            .filter(|&i| self.is_choice(i));
        let changed = hovered != self.hovered;
        self.hovered = hovered;
        changed
    }

    /// A click on shown row `row`: it is chosen, and what Enter would
    /// do then is done ([`PaletteKey::Run`] or [`PaletteKey::Close`]).
    /// `None` for a header or no row.
    pub fn click(&mut self, row: usize) -> Option<PaletteKey> {
        if row >= self.shown {
            return None;
        }
        let i = self.first + row;
        if !self.is_choice(i) {
            return None;
        }
        self.select(i);
        Some(self.run_selected())
    }

    /// What to draw.
    pub fn view(&self) -> PaletteView<'_> {
        let shown = self.shown.min(self.lines.len().saturating_sub(self.first));
        let rows = self.lines[self.first..self.first + shown]
            .iter()
            .map(|line| match *line {
                Line::Header(section) => RowView {
                    title: section.title(),
                    marks: &[],
                    keys: &[],
                    swatch: None,
                    color: None,
                    header: true,
                },
                Line::Item(m) => {
                    let m = &self.matches[m];
                    let entry = &self.entries[m.entry];
                    RowView {
                        title: &entry.title,
                        marks: &self.marks[m.marks.clone()],
                        keys: &entry.keys,
                        swatch: entry.swatch.as_ref(),
                        color: entry.color,
                        header: false,
                    }
                }
                Line::New => RowView {
                    title: &self.new_title,
                    marks: &[],
                    keys: &[],
                    swatch: None,
                    color: self.new_color,
                    header: false,
                },
            })
            .collect();
        let row_of = |i: usize| {
            (self.first..self.first + shown)
                .contains(&i)
                .then(|| i - self.first)
        };
        let (placeholder, no_matches) = match self.mode {
            Mode::Commands => (PLACEHOLDER, NO_MATCHES),
            Mode::Themes => (THEME_PLACEHOLDER, NO_THEMES),
            Mode::Colors => (COLOR_PLACEHOLDER, NO_COLORS),
            Mode::Layouts if self.entries.is_empty() => (LAYOUT_PLACEHOLDER, NO_LAYOUTS_AT_ALL),
            Mode::Layouts => (LAYOUT_PLACEHOLDER, NO_LAYOUTS),
            Mode::SaveLayout => (SAVE_LAYOUT_PLACEHOLDER, NO_LAYOUT_NAME),
        };
        PaletteView {
            query: self.query.text(),
            cursor: self.query.cursor(),
            selection: self.query.selection(),
            preedit: self.query.preedit(),
            placeholder,
            no_matches,
            rows,
            selected: row_of(self.selected).filter(|_| self.is_choice(self.selected)),
            hovered: self.hovered.and_then(row_of),
            first: self.first,
            total: self.lines.len(),
            chips: Vec::new(),
            status: &self.status,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::text_field::MemoryClipboard;

    const NONE: Modifiers = Modifiers::empty();
    const CTRL: Modifiers = Modifiers::CTRL;
    const CMD: Modifiers = Modifiers::SUPER;

    fn named(key: NamedKey) -> KeyEvent {
        KeyEvent {
            key: Key::Named(key),
            ..KeyEvent::default()
        }
    }

    fn char_key(c: char) -> KeyEvent {
        KeyEvent {
            key: Key::Char(c),
            text: Some(c.to_string()),
            ..KeyEvent::default()
        }
    }

    /// A key pressed with `mods` held, the clipboard a test's own.
    fn press(p: &mut CommandPalette, key: &KeyEvent, mods: Modifiers) -> PaletteKey {
        p.key(key, mods, &mut MemoryClipboard::default())
    }

    fn every_action() -> Vec<Entry> {
        Action::simple()
            .map(|a| Entry::action(a.clone(), Vec::new()))
            .collect()
    }

    fn titles(p: &CommandPalette) -> Vec<&str> {
        p.matches().map(|e| e.title.as_str()).collect()
    }

    fn typed(query: &str) -> CommandPalette {
        let mut p = CommandPalette::new(every_action(), &[], true);
        p.insert(query);
        p
    }

    #[test]
    fn queries_find_the_best_match_first() {
        assert_eq!(typed("spr").selected().unwrap().title, "Split Pane Right");
        assert_eq!(typed("nt").selected().unwrap().title, "New Tab");
        assert_eq!(
            typed("copy mode").selected().unwrap().title,
            "Toggle Copy Mode"
        );
        assert_eq!(typed("zoom").selected().unwrap().title, "Toggle Pane Zoom");
        // "pwd" finds Move Pane to New Window first (P, W at word starts).
        assert_eq!(
            typed("passwd").selected().unwrap().title,
            "Open Password Manager"
        );
        assert!(typed("xyzzy").is_empty());
    }

    #[test]
    fn keywords_and_names_match_too() {
        let p = typed("vertical");
        assert_eq!(p.selected().unwrap().title, "Split Pane Right");
        assert_eq!(
            p.view().rows[0].marks,
            &[] as &[usize],
            "nothing in the title"
        );
        let p = typed("split_right");
        assert_eq!(p.selected().unwrap().title, "Split Pane Right");
        let p = typed("keychain");
        assert_eq!(titles(&p), ["Open Password Manager"]);
    }

    #[test]
    fn matched_title_characters_are_marked() {
        let p = typed("spr");
        let row = p.view().rows[0];
        assert_eq!(row.title, "Split Pane Right");
        assert_eq!(row.marks, [0, 1, 11]);
        // Words found in a keyword are not marked, those in the title
        // are.
        let p = typed("split vertical");
        assert_eq!(titles(&p), ["Split Pane Right"]);
        assert_eq!(p.view().rows[0].marks, [0, 1, 2, 3, 4]);
        let p = typed("closed tab");
        let row = p.view().rows[0];
        assert_eq!(row.title, "Undo Close");
        assert_eq!(row.marks, &[] as &[usize], "the keyword \"closed tab\"");
    }

    #[test]
    fn a_match_never_runs_from_the_title_into_a_keyword() {
        // Each of these was listed once by letters found partly in the
        // title and partly in the keywords (or across keywords).
        for (query, unrelated) in [
            ("split", "Close Pane"),
            ("split", "Select Theme…"),
            ("close", "Select Theme…"),
            ("close", "Open Config File"),
            ("close", "Show Command Palette"),
            ("copy", "Toggle Broadcast Input"),
            ("copy", "Toggle Secure Keyboard Entry"),
            ("undo", "Open Config File"),
            ("undo", "Toggle Secure Keyboard Entry"),
            ("dark", "Open Password Manager"),
            ("dark", "Reset and Clear Terminal"),
            ("tab", "Scroll to Top"),
            ("tab", "Split Pane Down"),
            ("tab", "Set Mark"),
            ("evil", "Toggle Copy Mode"),
            ("evil", "Split Pane Right"),
        ] {
            assert!(
                !titles(&typed(query)).contains(&unrelated),
                "{query:?} lists {unrelated}"
            );
        }
        // What a title, a keyword or the name holds on its own still
        // matches, the title first.
        assert_eq!(
            titles(&typed("split")),
            ["Split Pane Down", "Split Pane Right"]
        );
        assert_eq!(typed("dark").selected().unwrap().title, "Select Theme…");
        assert_eq!(
            titles(&typed("zoom"))[0],
            "Toggle Pane Zoom",
            "before the keyword \"zoom\" of Reset Font Size"
        );
        assert!(titles(&typed("zoom")).contains(&"Reset Font Size"));
        // Every word of a query is looked for on its own.
        assert_eq!(titles(&typed("clear screen"))[0], "Clear Scrollback");
        assert!(typed("split nothing").is_empty());
    }

    #[test]
    fn recent_commands_come_first_then_the_rest_alphabetically() {
        let recent = [
            "new_tab".to_owned(),
            "copy_mode".to_owned(),
            "gone".to_owned(),
        ];
        let p = CommandPalette::new(every_action(), &recent, true);
        let all = titles(&p);
        assert_eq!(
            all[..3],
            ["New Tab", "Toggle Copy Mode", "Clear Paste History"]
        );
        let rest = &all[2..];
        let mut sorted = rest.to_vec();
        sorted.sort_by_key(|t| t.to_lowercase());
        assert_eq!(rest, sorted);
        assert_eq!(all.len(), Action::simple().count());
        // Among equal matches, the recent one first.
        let next = vec![
            Entry::action(Action::NextTab, vec![]),
            Entry::action(Action::NextPane, vec![]),
        ];
        let mut p = CommandPalette::new(next.clone(), &[], true);
        p.insert("next");
        assert_eq!(titles(&p), ["Next Tab", "Next Pane"], "shorter first");
        let mut p = CommandPalette::new(next, &["next_pane".to_owned()], true);
        p.insert("next");
        assert_eq!(titles(&p), ["Next Pane", "Next Tab"]);
    }

    #[test]
    fn keys_choose_and_enter_runs() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        p.set_shown(5);
        assert_eq!(
            press(&mut p, &named(NamedKey::ArrowUp), NONE),
            PaletteKey::Redraw
        );
        assert_eq!(p.view().selected, Some(0), "stops at the top");
        press(&mut p, &named(NamedKey::ArrowDown), NONE);
        press(&mut p, &char_key('n'), CTRL);
        assert_eq!(p.view().selected, Some(2));
        press(&mut p, &char_key('p'), CTRL);
        assert_eq!(p.view().selected, Some(1));
        press(&mut p, &named(NamedKey::PageDown), NONE);
        let view = p.view();
        assert_eq!((view.first, view.selected), (2, Some(4)), "scrolled");
        press(&mut p, &named(NamedKey::End), NONE);
        let view = p.view();
        assert_eq!(view.first + view.selected.unwrap(), view.total - 1);
        assert_eq!(view.rows.len(), 5);
        press(&mut p, &named(NamedKey::Home), NONE);
        assert_eq!((p.view().first, p.view().selected), (0, Some(0)));
        press(&mut p, &named(NamedKey::ArrowDown), CMD);
        assert_eq!(p.view().first + p.view().selected.unwrap(), p.len() - 1);
        press(&mut p, &named(NamedKey::ArrowUp), CMD);
        assert_eq!(p.view().selected, Some(0));
        let first = p.selected().unwrap().command.clone();
        assert_eq!(
            press(&mut p, &named(NamedKey::Enter), NONE),
            PaletteKey::Run(first)
        );
    }

    #[test]
    fn typing_filters_and_other_keys() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        for c in "nt".chars() {
            assert_eq!(press(&mut p, &char_key(c), NONE), PaletteKey::Redraw);
        }
        assert_eq!(p.query(), "nt");
        assert_eq!(p.selected().unwrap().title, "New Tab");
        assert_eq!(
            press(&mut p, &named(NamedKey::Backspace), NONE),
            PaletteKey::Redraw
        );
        assert_eq!(p.query(), "n");
        assert_eq!(
            press(&mut p, &named(NamedKey::Escape), NONE),
            PaletteKey::Close
        );
        assert_eq!(press(&mut p, &char_key('g'), CTRL), PaletteKey::Close);
        assert_eq!(press(&mut p, &char_key('t'), CMD), PaletteKey::Bindings);
        let mut release = char_key('x');
        release.state = KeyState::Release;
        assert_eq!(press(&mut p, &release, NONE), PaletteKey::Swallowed);
        assert_eq!(p.query(), "n");
        p.insert("othing matches this");
        assert!(p.is_empty());
        assert_eq!(
            press(&mut p, &named(NamedKey::Enter), NONE),
            PaletteKey::Swallowed
        );
        assert_eq!(
            press(&mut p, &named(NamedKey::ArrowDown), NONE),
            PaletteKey::Redraw
        );
        assert_eq!(p.view().selected, None);
        assert_eq!(
            press(&mut p, &named(NamedKey::Enter), CMD),
            PaletteKey::Bindings
        );
    }

    #[test]
    fn keys_the_query_does_not_use_go_to_the_keybindings() {
        let alt = Modifiers::ALT;
        for mac in [true, false] {
            let mut p = CommandPalette::new(every_action(), &[], mac);
            // f11 is toggle_fullscreen, tab nothing: the window looks.
            for key in [NamedKey::F(11), NamedKey::Tab, NamedKey::Insert] {
                assert_eq!(press(&mut p, &named(key), NONE), PaletteKey::Bindings);
            }
            let shift_insert = press(&mut p, &named(NamedKey::Insert), Modifiers::SHIFT);
            assert_eq!(shift_insert, PaletteKey::Bindings, "paste_selection");
            assert_eq!(p.query(), "");
        }
        // Linux: alt+1 is goto_tab, alt+left focus_pane_left, not text.
        let mut linux = CommandPalette::new(every_action(), &[], false);
        assert_eq!(press(&mut linux, &char_key('1'), alt), PaletteKey::Bindings);
        let alt_left = press(&mut linux, &named(NamedKey::ArrowLeft), alt);
        assert_eq!(alt_left, PaletteKey::Bindings);
        let alt_shift_up = press(
            &mut linux,
            &named(NamedKey::ArrowUp),
            alt | Modifiers::SHIFT,
        );
        assert_eq!(
            alt_shift_up,
            PaletteKey::Bindings,
            "jump_to_previous_prompt"
        );
        assert_eq!(linux.query(), "");
        // macOS: Option types characters and moves by words.
        let mut mac = CommandPalette::new(every_action(), &[], true);
        let mut option_p = char_key('π');
        option_p.key = Key::Char('p');
        assert_eq!(press(&mut mac, &option_p, alt), PaletteKey::Redraw);
        assert_eq!(mac.query(), "π");
        let option_left = press(&mut mac, &named(NamedKey::ArrowLeft), alt);
        assert_eq!(option_left, PaletteKey::Redraw);
    }

    #[test]
    fn the_query_edits_like_the_settings_windows_fields() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        let mut clipboard = MemoryClipboard(Some("split".into()));
        assert_eq!(
            p.key(&char_key('v'), CMD, &mut clipboard),
            PaletteKey::Redraw
        );
        assert_eq!(p.query(), "split");
        assert_eq!(p.selected().unwrap().title, "Split Pane Down");
        p.insert(" right");
        // Option deletes a word, even where it composes characters.
        let mut option_backspace = named(NamedKey::Backspace);
        option_backspace.mods = Modifiers::empty();
        press(&mut p, &option_backspace, Modifiers::ALT);
        assert_eq!(p.query(), "split ");
        // Select all and copy; cut empties the query.
        press(&mut p, &char_key('a'), CMD);
        p.key(&char_key('c'), CMD, &mut clipboard);
        assert_eq!(clipboard.0.as_deref(), Some("split "));
        p.key(&char_key('x'), CMD, &mut clipboard);
        assert_eq!(p.query(), "");
        assert_eq!(p.len(), Action::simple().count(), "everything again");
        // A paste is one line, control characters left out.
        assert!(p.insert("new\ttab\u{7}"));
        assert_eq!(p.query(), "new tab");
        assert!(!p.insert("\u{7}"), "nothing changed");
    }

    #[test]
    fn the_mouse_hovers_clicks_and_scrolls() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        p.set_shown(4);
        assert!(p.hover(Some(2)));
        assert!(!p.hover(Some(2)));
        assert_eq!(p.view().hovered, Some(2));
        assert!(p.scroll(-3));
        assert_eq!(p.view().first, 3);
        assert_eq!(p.view().selected, None, "scrolled out of view");
        assert_eq!(p.view().hovered, None);
        assert!(p.scroll(10));
        assert_eq!(p.view().first, 0);
        assert!(!p.scroll(1));
        assert!(p.scroll(-1000));
        assert_eq!(p.view().first, p.len() - 4);
        let third = p.matches().nth(p.len() - 2).unwrap().command.clone();
        assert_eq!(p.click(2), Some(PaletteKey::Run(third)));
        assert_eq!(p.click(4), None, "not shown");
        assert!(p.hover(None));
    }

    #[test]
    fn key_chips_per_platform() {
        let chips = |s: &str, platform| key_chips(&s.parse().unwrap(), platform);
        assert_eq!(chips("cmd+shift+d", Platform::MacOs), ["⇧", "⌘", "D"]);
        assert_eq!(
            chips("ctrl+alt+shift+z", Platform::MacOs),
            ["⌃", "⌥", "⇧", "Z"]
        );
        assert_eq!(chips("cmd+shift+enter", Platform::MacOs), ["⇧", "⌘", "↩"]);
        assert_eq!(
            chips("ctrl+shift+e", Platform::Linux),
            ["Ctrl", "Shift", "E"]
        );
        assert_eq!(chips("super+p", Platform::Linux), ["Super", "P"]);
        assert_eq!(chips("alt+left", Platform::Linux), ["Alt", "←"]);
        assert_eq!(chips("shift+pageup", Platform::Linux), ["Shift", "PgUp"]);
        assert_eq!(chips("f11", Platform::Linux), ["F11"]);
    }

    #[test]
    fn the_chips_show_the_key_the_platform_would() {
        let mac = Keybindings::defaults(Platform::MacOs);
        let linux = Keybindings::defaults(Platform::Linux);
        let chips = |k: &Keybindings, a: Action, p| shortcut_chips(k, &a, p);
        let mac_chips = |a| chips(&mac, a, Platform::MacOs);
        let linux_chips = |a| chips(&linux, a, Platform::Linux);
        // Command first on macOS (ctrl+pagedown has fewer modifiers).
        assert_eq!(mac_chips(Action::NextTab), ["⇧", "⌘", "]"]);
        assert_eq!(mac_chips(Action::DecreaseFontSize), ["⌘", "-"]);
        assert_eq!(mac_chips(Action::ToggleFullscreen), ["⌃", "⌘", "F"]);
        assert_eq!(mac_chips(Action::SplitRight), ["⌘", "D"]);
        assert_eq!(mac_chips(Action::CloseWindow), ["⌃", "⇧", "Q"]);
        assert_eq!(mac_chips(Action::CommandPalette), ["⌘", "P"]);
        // The fewest modifiers on Linux.
        assert_eq!(linux_chips(Action::NextPane), ["Ctrl", "Tab"]);
        assert_eq!(linux_chips(Action::SplitRight), ["Ctrl", "Shift", "E"]);
        assert_eq!(linux_chips(Action::CommandPalette), ["Super", "P"]);
        assert!(linux_chips(Action::Quit).is_empty(), "unbound");
        // The user's [keybindings] count.
        let mut custom = Keybindings::defaults(Platform::Linux);
        custom.unbind("super+p".parse().unwrap());
        assert_eq!(
            chips(&custom, Action::CommandPalette, Platform::Linux),
            ["Ctrl", "Alt", "Shift", "P"]
        );
        custom.unbind("ctrl+alt+shift+p".parse().unwrap());
        assert!(chips(&custom, Action::CommandPalette, Platform::Linux).is_empty());
    }

    #[test]
    fn running_an_entry_does_what_its_keys_do() {
        for platform in Platform::ALL {
            let keys = Keybindings::defaults(platform);
            for action in Action::simple() {
                let chips = shortcut_chips(&keys, action, platform);
                let entry = Entry::action(action.clone(), chips);
                let mut p = CommandPalette::new(vec![entry], &[], true);
                let run = press(&mut p, &named(NamedKey::Enter), NONE);
                assert_eq!(run, PaletteKey::Run(Command::Action(action.clone())));
                // The keys it shows run the same action.
                if let Some(combo) = shown_shortcut(&keys, action, platform) {
                    let event = crate::script::key_event(combo);
                    let bound = keys.lookup(&event).map(|b| &b.action);
                    assert_eq!(bound, Some(action), "{platform}: {combo}");
                }
            }
        }
    }

    #[test]
    fn the_palettes_own_key_and_escape_close_it() {
        let mut p = CommandPalette::new(every_action(), &[], true);
        let mut cmd_p = char_key('p');
        cmd_p.text = None;
        // The window looks the key up: `command_palette` closes it.
        assert_eq!(press(&mut p, &cmd_p, CMD), PaletteKey::Bindings);
        let keys = Keybindings::defaults(Platform::MacOs);
        let mut bound = cmd_p.clone();
        bound.mods = CMD;
        let action = keys.lookup(&bound).map(|b| &b.action);
        assert_eq!(action, Some(&Action::CommandPalette));
        assert_eq!(
            press(&mut p, &named(NamedKey::Escape), NONE),
            PaletteKey::Close
        );
    }

    #[test]
    fn commands_that_could_do_nothing_are_left_out() {
        let alone = Situation {
            panes: 1,
            tabs: 1,
            windows: 1,
            active_tab: 0,
            font_size: 13.0,
            configured_font_size: 13.0,
            font_sizes: (4.0, 200.0),
            mac: true,
            ..Situation::default()
        };
        let useful = |a: Action, s: &Situation| is_useful(&a, s);
        for action in [
            Action::FocusPaneLeft,
            Action::NextPane,
            Action::ResizePaneDown,
            Action::ToggleZoom,
            Action::EqualizePanes,
            Action::ToggleBroadcastInput,
            Action::NextTab,
            Action::CloseOtherTabs,
            Action::MoveTabToNewWindow,
            Action::MoveTabLeft,
            Action::GotoTab(1),
            Action::UndoClose,
            Action::Copy,
            Action::ResetFontSize,
            Action::PasteSelection,
            Action::CommandPalette,
            Action::SwapPaneWith,
            Action::MovePaneTo,
            Action::UseSelectionForFind,
            Action::CloseOtherTabs,
            Action::MoveTabToNewWindow,
            // Nothing copied or pasted yet, nothing searched for, no
            // shell integration marks.
            Action::PasteHistory,
            Action::ClearPasteHistory,
            Action::FindNext,
            Action::FindPrevious,
            Action::JumpToPreviousPrompt,
            Action::JumpToNextPrompt,
            Action::SelectLastCommandOutput,
        ] {
            assert!(!useful(action.clone(), &alone), "{action}");
        }
        // A pane of another window to swap with.
        let two_windows = Situation {
            windows: 2,
            ..alone
        };
        assert!(useful(Action::SwapPaneWith, &two_windows));
        assert!(useful(Action::MovePaneTo, &two_windows));
        for action in [
            Action::SplitRight,
            Action::NewTab,
            Action::ClosePane,
            Action::IncreaseFontSize,
            Action::Hide,
            Action::ToggleSecureInput,
            Action::Find,
        ] {
            assert!(useful(action.clone(), &alone), "{action}");
        }
        // Two panes in the second of three tabs, zoomed in, a pane closed,
        // text selected.
        let busy = Situation {
            panes: 2,
            tabs: 3,
            active_tab: 1,
            can_undo_close: true,
            has_selection: true,
            paste_history: true,
            prompt_above: true,
            last_output: true,
            font_size: 15.0,
            ..alone
        };
        for action in [
            Action::FocusPaneLeft,
            Action::ToggleZoom,
            Action::NextTab,
            Action::MoveTabLeft,
            Action::MoveTabRight,
            Action::GotoTab(3),
            Action::UndoClose,
            Action::Copy,
            Action::UseSelectionForFind,
            Action::ResetFontSize,
            Action::PasteHistory,
            Action::ClearPasteHistory,
            Action::FindNext,
            Action::JumpToPreviousPrompt,
            Action::SelectLastCommandOutput,
        ] {
            assert!(useful(action.clone(), &busy), "{action}");
        }
        assert!(!useful(Action::JumpToNextPrompt, &busy), "at the bottom");
        // A search to go on with, nothing selected.
        let searched = Situation {
            search: true,
            ..alone
        };
        assert!(useful(Action::FindNext, &searched));
        assert!(useful(Action::FindPrevious, &searched));
        assert!(!useful(Action::GotoTab(2), &busy), "the active tab");
        let last = Situation {
            active_tab: 2,
            ..busy
        };
        assert!(!useful(Action::MoveTabRight, &last));
        let biggest = Situation {
            font_size: 200.0,
            ..busy
        };
        assert!(!useful(Action::IncreaseFontSize, &biggest));
        assert!(useful(Action::DecreaseFontSize, &biggest));
        let linux = Situation {
            mac: false,
            ..alone
        };
        assert!(!useful(Action::Hide, &linux));
        assert!(!useful(Action::ToggleSecureInput, &linux));
        assert!(useful(Action::PasteSelection, &linux));
    }

    #[test]
    fn tab_entries() {
        let tab = meltty_mux::Tab::new(1_u64).id();
        let mut entries = every_action();
        entries.push(Entry::tab(
            tab,
            "vim\x1b[31m main.rs",
            vec!["⌘".into(), "2".into()],
        ));
        let mut p = CommandPalette::new(entries, &[], true);
        p.insert("main");
        let entry = p.selected().unwrap();
        assert_eq!(entry.title, "Go to Tab: vim[31m main.rs");
        assert_eq!(entry.command, Command::Tab(tab));
        assert_eq!(entry.name(), None);
        assert_eq!(p.view().rows[0].keys, ["⌘", "2"]);
    }

    /// Themes in the order of the real list: light ones, then dark ones.
    fn themes(current: Option<&str>) -> CommandPalette {
        let strip = [Rgb::new(1, 2, 3); 8];
        let theme = |name, family, section| Entry::theme(name, family, section, strip);
        let entries = vec![
            theme("One Light", "One", Section::Light),
            theme("Solarized Light", "Solarized", Section::Light),
            theme("Tokyo Night Day", "Tokyo Night", Section::Light),
            theme("Nordfox", "Nightfox", Section::Dark),
            theme("Nord", "Nord", Section::Dark),
            theme("Solarized Dark", "Solarized", Section::Dark),
        ];
        CommandPalette::themes(entries, current, true)
    }

    /// The rows shown: headers in brackets.
    fn rows(p: &CommandPalette) -> Vec<String> {
        p.view()
            .rows
            .iter()
            .map(|r| {
                if r.header {
                    format!("[{}]", r.title)
                } else {
                    r.title.to_owned()
                }
            })
            .collect()
    }

    #[test]
    fn themes_are_listed_under_light_and_dark_headers() {
        let p = themes(Some("Nord"));
        assert_eq!(p.mode(), Mode::Themes);
        assert_eq!(
            rows(&p),
            [
                "[Light]",
                "One Light",
                "Solarized Light",
                "Tokyo Night Day",
                "[Dark]",
                "Nordfox",
                "Nord",
                "Solarized Dark"
            ]
        );
        assert_eq!(p.lines(), 8);
        assert_eq!(p.len(), 6);
        // The theme in effect is chosen.
        assert_eq!(p.selected().unwrap().command, Command::Theme("Nord".into()));
        assert_eq!(p.view().selected, Some(6));
        let view = p.view();
        assert_eq!(view.placeholder, THEME_PLACEHOLDER);
        assert_eq!(view.rows[1].swatch, Some(&[Rgb::new(1, 2, 3); 8]));
        assert!(view.rows[1].keys.is_empty());
        // Unknown: the first theme.
        let p = themes(Some("Not Built In"));
        assert_eq!(p.selected().unwrap().title, "One Light");
        assert_eq!(p.view().selected, Some(1));
    }

    #[test]
    fn layouts_are_found_by_name_and_tab_names() {
        let entries = || {
            vec![
                Entry::layout("dev", vec!["code".into(), "server".into()]),
                Entry::layout("logs", Vec::new()),
                Entry::layout("ops", vec!["htop".into()]),
            ]
        };
        let mut p = CommandPalette::layouts(entries(), true);
        assert_eq!(p.mode(), Mode::Layouts);
        assert_eq!(rows(&p), ["dev", "logs", "ops"]);
        assert_eq!(p.view().placeholder, LAYOUT_PLACEHOLDER);
        p.insert("serv");
        assert_eq!(rows(&p), ["dev"]);
        let enter = named(NamedKey::Enter);
        let open = PaletteKey::Run(Command::OpenLayout("dev".into()));
        assert_eq!(press(&mut p, &enter, NONE), open);
        p.insert("zzz");
        assert_eq!(p.view().no_matches, NO_LAYOUTS);
        let empty = CommandPalette::layouts(Vec::new(), true);
        assert_eq!(empty.view().no_matches, NO_LAYOUTS_AT_ALL);
    }

    #[test]
    fn saving_a_layout_takes_a_new_name_or_a_second_enter() {
        let existing = ["dev".to_owned(), "logs".to_owned()];
        let enter = named(NamedKey::Enter);
        let mut p = CommandPalette::save_layout(&existing, true);
        assert_eq!(p.mode(), Mode::SaveLayout);
        assert_eq!(rows(&p), ["dev", "logs"]);
        let view = p.view();
        assert_eq!(view.placeholder, SAVE_LAYOUT_PLACEHOLDER);
        assert_eq!(view.selected, Some(0));
        // A new name comes first, and Enter saves under it.
        p.insert(" work ");
        assert_eq!(rows(&p), ["Save as “work”"]);
        let save = |name: &str| PaletteKey::Run(Command::SaveLayout(name.into()));
        assert_eq!(press(&mut p, &enter, NONE), save("work"));
        // A name that cannot be one says why and stays.
        let mut p = CommandPalette::save_layout(&existing, true);
        p.insert(&"x".repeat(65));
        assert_eq!(press(&mut p, &enter, NONE), PaletteKey::Redraw);
        assert_eq!(p.view().status, "64 characters at most");
        // A layout of that name asks for a second Enter.
        let mut p = CommandPalette::save_layout(&existing, true);
        p.insert("dev");
        assert_eq!(rows(&p), ["dev"]);
        assert_eq!(press(&mut p, &enter, NONE), PaletteKey::Redraw);
        assert_eq!(p.view().status, REPLACE_LAYOUT);
        assert_eq!(press(&mut p, &enter, NONE), save("dev"));
        // Typing more asks again.
        let mut p = CommandPalette::save_layout(&existing, true);
        p.insert("de");
        assert_eq!(rows(&p), ["Save as “de”", "dev"]);
        press(&mut p, &named(NamedKey::ArrowDown), NONE);
        assert_eq!(press(&mut p, &enter, NONE), PaletteKey::Redraw);
        p.insert("v");
        assert_eq!(p.view().status, "");
        assert_eq!(press(&mut p, &enter, NONE), PaletteKey::Redraw);
        // A click chooses and asks, a second click saves.
        let mut p = CommandPalette::save_layout(&existing, true);
        assert_eq!(p.click(1), Some(PaletteKey::Redraw));
        assert_eq!(p.click(1), Some(save("logs")));
        // Nothing typed and nothing to replace: the field says so.
        let p = CommandPalette::save_layout(&[], true);
        assert_eq!(p.view().no_matches, NO_LAYOUT_NAME);
        assert_eq!(p.view().selected, None);
    }

    #[test]
    fn pane_colours_stay_in_their_order_with_the_current_one_chosen() {
        let red = Rgb::new(0xc8, 0, 3);
        let entries = || {
            vec![
                Entry::color("None", None),
                Entry::color("Red", Some(red)),
                Entry::color("Orange", Some(Rgb::new(0xe0, 0x80, 0))),
                Entry::color("Green", Some(Rgb::new(0, 0xa0, 0))),
            ]
        };
        let p = CommandPalette::colors(entries(), Some(red), true);
        assert_eq!(p.mode(), Mode::Colors);
        assert_eq!(rows(&p), ["None", "Red", "Orange", "Green"]);
        assert_eq!(p.selected().unwrap().command, Command::PaneColor(Some(red)));
        let view = p.view();
        assert_eq!(view.placeholder, COLOR_PLACEHOLDER);
        assert_eq!(view.rows[1].color, Some(red));
        assert_eq!(view.rows[0].color, None);
        // A colour of its own not in the list (OSC 6): the first.
        let p = CommandPalette::colors(entries(), Some(Rgb::new(1, 2, 3)), true);
        assert_eq!(p.selected().unwrap().title, "None");
        // A hex colour the list lacks is offered as it is.
        let mut p = CommandPalette::colors(entries(), None, true);
        p.insert("#ff8800");
        let custom = Rgb::new(0xff, 0x88, 0);
        assert_eq!(p.view().rows[0].title, "Custom #ff8800");
        assert_eq!(p.view().rows[0].color, Some(custom));
        assert_eq!(
            press(&mut p, &named(NamedKey::Enter), NONE),
            PaletteKey::Run(Command::PaneColor(Some(custom)))
        );
        // A query finds by name, and by hex.
        let mut p = CommandPalette::colors(entries(), None, true);
        p.insert("gre");
        assert_eq!(p.selected().unwrap().title, "Green");
        let mut p = CommandPalette::colors(entries(), None, true);
        p.insert("#c80003");
        assert_eq!(p.selected().unwrap().title, "Red");
    }

    #[test]
    fn the_theme_in_effect_opens_in_the_middle_of_the_rows() {
        let mut entries = Vec::new();
        for i in 0..40 {
            let name: &'static str = Box::leak(format!("Theme {i:02}").into_boxed_str());
            entries.push(Entry::theme(name, "T", Section::Dark, [Rgb::default(); 8]));
        }
        let p = CommandPalette::themes(entries, Some("Theme 20"), true);
        let view = p.view();
        // Line 21 (the header is line 0), with 6 rows above it.
        assert_eq!(view.first, 21 - layout::MAX_ROWS / 2);
        assert_eq!(view.selected, Some(layout::MAX_ROWS / 2));
    }

    #[test]
    fn moving_through_themes_passes_over_headers() {
        let mut p = themes(Some("Tokyo Night Day"));
        p.set_shown(3);
        press(&mut p, &named(NamedKey::ArrowDown), NONE);
        assert_eq!(p.selected().unwrap().title, "Nordfox", "over [Dark]");
        press(&mut p, &named(NamedKey::ArrowUp), NONE);
        assert_eq!(p.selected().unwrap().title, "Tokyo Night Day");
        press(&mut p, &named(NamedKey::Home), NONE);
        assert_eq!(p.selected().unwrap().title, "One Light");
        assert_eq!(p.view().first, 0, "with its header");
        press(&mut p, &named(NamedKey::ArrowUp), NONE);
        assert_eq!(p.selected().unwrap().title, "One Light", "the top");
        assert_eq!(rows(&p), ["[Light]", "One Light", "Solarized Light"]);
        // Three rows a page: from line 1 to line 4, a header, so line 5.
        press(&mut p, &named(NamedKey::PageDown), NONE);
        assert_eq!(p.selected().unwrap().title, "Nordfox");
        press(&mut p, &named(NamedKey::PageUp), NONE);
        assert_eq!(p.selected().unwrap().title, "Solarized Light");
        press(&mut p, &named(NamedKey::End), NONE);
        assert_eq!(p.selected().unwrap().title, "Solarized Dark");
        assert_eq!(rows(&p), ["Nordfox", "Nord", "Solarized Dark"]);
        // From the first dark theme up: the header above it shows.
        press(&mut p, &named(NamedKey::ArrowUp), NONE);
        press(&mut p, &named(NamedKey::ArrowUp), NONE);
        assert_eq!(rows(&p), ["[Dark]", "Nordfox", "Nord"]);
        // Headers are not hovered or run.
        assert!(!p.hover(Some(0)));
        assert_eq!(p.view().hovered, None);
        assert_eq!(p.click(0), None);
        assert!(p.hover(Some(2)));
        let nord = PaletteKey::Run(Command::Theme("Nord".into()));
        assert_eq!(p.click(2), Some(nord.clone()));
        assert_eq!(press(&mut p, &named(NamedKey::Enter), NONE), nord);
    }

    #[test]
    fn the_theme_in_effect_is_neither_previewed_nor_written() {
        let mut p = themes(Some("Nord"));
        assert_eq!(p.selected().unwrap().title, "Nord");
        assert_eq!(p.chosen_theme(), None, "the configuration shows it");
        assert_eq!(
            press(&mut p, &named(NamedKey::Enter), NONE),
            PaletteKey::Close
        );
        press(&mut p, &named(NamedKey::ArrowDown), NONE);
        assert_eq!(p.chosen_theme(), Some("Solarized Dark"));
        press(&mut p, &named(NamedKey::ArrowUp), NONE);
        assert_eq!(p.chosen_theme(), None);
        let nord_row = p.view().selected.unwrap();
        assert_eq!(p.click(nord_row), Some(PaletteKey::Close));
        // Found by a query, it is still the one in effect.
        p.insert("nord");
        assert_eq!(p.selected().unwrap().title, "Nord");
        assert_eq!(p.chosen_theme(), None);
        // The first of equal titles is the one in effect.
        let strip = [Rgb::default(); 8];
        let twice = vec![
            Entry::theme("Ember", "", Section::Dark, strip),
            Entry::theme("Ember", "", Section::Dark, strip),
        ];
        let mut p = CommandPalette::themes(twice, Some("Ember"), true);
        assert_eq!(p.chosen_theme(), None);
        press(&mut p, &named(NamedKey::ArrowDown), NONE);
        assert_eq!(p.chosen_theme(), Some("Ember"));
        // Nothing in effect: the first theme, previewed.
        let p = themes(Some("Not Listed"));
        assert_eq!(p.chosen_theme(), Some("One Light"));
        let p = themes(None);
        assert_eq!(p.chosen_theme(), Some("One Light"));
    }

    #[test]
    fn a_query_lists_the_section_of_the_best_theme_first() {
        let mut p = themes(Some("One Light"));
        p.insert("nord");
        assert_eq!(rows(&p), ["[Dark]", "Nord", "Nordfox"], "shorter first");
        assert_eq!(p.selected().unwrap().title, "Nord");
        let mut p = themes(None);
        p.insert("solarized");
        assert_eq!(
            rows(&p),
            ["[Light]", "Solarized Light", "[Dark]", "Solarized Dark"]
        );
        p.insert(" dark");
        assert_eq!(rows(&p)[..2], ["[Dark]", "Solarized Dark"]);
        // The appearance and the family are search words too.
        let mut p = themes(None);
        p.insert("nightfox");
        assert_eq!(p.selected().unwrap().title, "Nordfox");
        let mut p = themes(None);
        p.insert("xyzzy");
        assert!(rows(&p).is_empty());
        assert_eq!(p.view().no_matches, NO_THEMES);
        assert_eq!(
            press(&mut p, &named(NamedKey::Enter), NONE),
            PaletteKey::Swallowed
        );
    }

    #[test]
    fn nord_finds_nord_among_the_real_themes() {
        let entries = crate::settings::themes::choices()
            .iter()
            .map(|c| {
                let section = if c.dark {
                    Section::Dark
                } else {
                    Section::Light
                };
                Entry::theme(&c.name, &c.family, section, c.strip)
            })
            .collect();
        let mut p = CommandPalette::themes(entries, None, true);
        p.insert("nord");
        assert_eq!(p.selected().unwrap().command, Command::Theme("Nord".into()));
        p.insert("\u{0}"); // Control characters do not get in.
        assert_eq!(p.query(), "nord");
    }

    #[test]
    fn a_theme_is_written_where_the_setting_keeps_it() {
        use meltty_config::ThemeMode;
        let single = ThemeSetting::Single("Nord".into());
        assert_eq!(theme_key(&single, Appearance::Light), "theme");
        let both = |mode| ThemeSetting::ByAppearance {
            mode,
            light: "One Light".into(),
            dark: "Nord".into(),
        };
        let system = both(ThemeMode::System);
        assert_eq!(theme_key(&system, Appearance::Light), "theme.light");
        assert_eq!(theme_key(&system, Appearance::Dark), "theme.dark");
        // A fixed mode: the theme it uses.
        assert_eq!(
            theme_key(&both(ThemeMode::Light), Appearance::Dark),
            "theme.light"
        );
        assert_eq!(
            theme_key(&both(ThemeMode::Dark), Appearance::Light),
            "theme.dark"
        );
        // The default follows the system.
        assert_eq!(
            theme_key(&ThemeSetting::default(), Appearance::Dark),
            "theme.dark"
        );
    }
}
