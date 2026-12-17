//! What the settings window shows for every option: the page and section
//! it is on, its title, a one-line description and the kind of control
//! that edits it.
//!
//! The schema ([`crate::schema`]) stays the one source of truth for
//! names, types and defaults: values are read from a serialized
//! [`Config`] ([`OptionValues`]) and checked by loading the edited file,
//! so the settings window accepts exactly what the file does. Tests keep
//! this table complete (every option of the schema is here) and its
//! ranges and choices in sync with the schema's.

use std::fmt;
use std::sync::OnceLock;

use crate::platform::Platform;
use crate::schema::{Config, modifiers_to_string};
use crate::theme::{self, Appearance as ThemeAppearance, ThemeMode, ThemeSetting};

/// A page of the settings window, in sidebar order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Page {
    /// Theme, fonts and the cursor.
    Appearance,
    /// Every colour of the theme.
    Colors,
    /// Window size, padding, decorations.
    Window,
    /// The tab bar.
    Tabs,
    /// Split panes.
    Panes,
    /// The shell, scrollback, clipboard and paste.
    Terminal,
    /// Mouse, selection and links.
    Mouse,
    /// Option as Alt, the global hotkey, default keybindings.
    Keyboard,
    /// The bell and desktop notifications.
    Notifications,
    /// Shell integration and prompt marks.
    ShellIntegration,
    /// Rarely changed options.
    Advanced,
    /// The keybinding editor.
    Keybindings,
}

impl Page {
    /// Every page in sidebar order.
    pub const ALL: [Page; 12] = [
        Page::Appearance,
        Page::Colors,
        Page::Window,
        Page::Tabs,
        Page::Panes,
        Page::Terminal,
        Page::Mouse,
        Page::Keyboard,
        Page::Notifications,
        Page::ShellIntegration,
        Page::Advanced,
        Page::Keybindings,
    ];

    /// The title in the sidebar and above the page.
    pub fn title(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Colors => "Colours",
            Page::Window => "Window",
            Page::Tabs => "Tabs",
            Page::Panes => "Panes",
            Page::Terminal => "Terminal",
            Page::Mouse => "Mouse",
            Page::Keyboard => "Keyboard",
            Page::Notifications => "Notifications & Bell",
            Page::ShellIntegration => "Shell Integration",
            Page::Advanced => "Advanced",
            Page::Keybindings => "Keybindings",
        }
    }

    /// A short name for the command line (`--settings-page colors`).
    pub fn slug(self) -> &'static str {
        match self {
            Page::Appearance => "appearance",
            Page::Colors => "colors",
            Page::Window => "window",
            Page::Tabs => "tabs",
            Page::Panes => "panes",
            Page::Terminal => "terminal",
            Page::Mouse => "mouse",
            Page::Keyboard => "keyboard",
            Page::Notifications => "notifications",
            Page::ShellIntegration => "shell-integration",
            Page::Advanced => "advanced",
            Page::Keybindings => "keybindings",
        }
    }

    /// The page with this slug or title (case-insensitive; `colours` is
    /// `colors`).
    pub fn from_name(name: &str) -> Option<Page> {
        let name = name.trim();
        if name.eq_ignore_ascii_case("colours") {
            return Some(Page::Colors);
        }
        Page::ALL
            .into_iter()
            .find(|p| p.slug().eq_ignore_ascii_case(name) || p.title().eq_ignore_ascii_case(name))
    }
}

impl fmt::Display for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.title())
    }
}

/// One value of a [`OptionKind::Choice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    /// As written in the file.
    pub value: &'static str,
    /// As shown in the dropdown.
    pub label: &'static str,
}

const fn choice(value: &'static str, label: &'static str) -> Choice {
    Choice { value, label }
}

/// Which side of [`OptionKind::Padding`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Left and right.
    X,
    /// Top and bottom.
    Y,
}

/// What kind of value an option holds, and so which control edits it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OptionKind {
    /// A switch.
    Bool,
    /// A number field with a stepper.
    Float {
        /// Smallest accepted value.
        min: f64,
        /// Largest accepted value.
        max: f64,
        /// What the stepper adds or takes away.
        step: f64,
    },
    /// An integer field with a stepper.
    Int {
        /// Smallest accepted value.
        min: i64,
        /// Largest accepted value.
        max: i64,
        /// What the stepper adds or takes away.
        step: i64,
    },
    /// One of a few names: a dropdown.
    Choice(&'static [Choice]),
    /// A line of text.
    Text {
        /// An empty field removes the option (it is unset by default).
        empty_unsets: bool,
        /// Shown in the empty field.
        placeholder: &'static str,
    },
    /// A colour: a swatch and a hex field.
    Color {
        /// The option can be unset (an empty field).
        optional: bool,
    },
    /// A font family, picked from the installed ones.
    FontFamily {
        /// The option can be unset ("same as the font family").
        optional: bool,
    },
    /// The theme of one appearance (`theme.light`, `theme.dark`), picked
    /// from the built-in ones.
    Theme(ThemeAppearance),
    /// Modifier names joined by `+` (`cmd`, `ctrl+shift`, `none`).
    Modifiers,
    /// A key combo, recorded from the keyboard; empty is none.
    KeyCombo,
    /// An array of strings, edited as one comma-separated line (an item
    /// with a comma in quotes).
    List {
        /// Shown in the empty field.
        placeholder: &'static str,
    },
    /// One side of `window.padding` (written as a whole).
    Padding(Axis),
    /// A table or array of tables the settings window does not edit:
    /// shown with its size and an "Edit in meltty.toml" button.
    Table,
    /// The keybinding table: the keybinding editor.
    Keybindings,
}

/// What the settings window shows for one option.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OptionInfo {
    /// The dotted path in the file (`window.opacity`).
    pub path: &'static str,
    /// Where it is shown.
    pub page: Page,
    /// The section of the page.
    pub section: &'static str,
    /// The row's title.
    pub title: &'static str,
    /// One line under the title.
    pub description: &'static str,
    /// The control.
    pub kind: OptionKind,
}

impl OptionInfo {
    /// The path the settings window writes: `window.padding` for both
    /// sides of the padding, else [`path`](Self::path).
    pub fn write_path(&self) -> &'static str {
        match self.kind {
            OptionKind::Padding(_) => "window.padding",
            _ => self.path,
        }
    }

    /// Whether the option only has an effect on one platform.
    pub fn platforms(&self) -> &'static [Platform] {
        match self.path {
            "window.blur" | "macos.option_as_alt" => &[Platform::MacOs],
            "window.menu_button" => &[Platform::Linux],
            _ => &Platform::ALL,
        }
    }

    /// Whether `query` (words, case-insensitive) matches the option's
    /// title, description, path, section or page: every word must be
    /// found in one of them.
    pub fn matches(&self, query: &str) -> bool {
        let haystack = [
            self.title,
            self.description,
            self.path,
            self.section,
            self.page.title(),
        ];
        query.split_whitespace().all(|word| {
            let word = word.to_lowercase();
            haystack.iter().any(|h| h.to_lowercase().contains(&word))
        })
    }
}

/// Every option in display order: by page, then section.
pub fn options() -> &'static [OptionInfo] {
    OPTIONS
}

/// The option at `path`, if the settings window shows one there.
pub fn option(path: &str) -> Option<&'static OptionInfo> {
    OPTIONS.iter().find(|o| o.path == path)
}

/// The options shown on `page`, in order.
pub fn page_options(page: Page) -> impl Iterator<Item = &'static OptionInfo> {
    OPTIONS.iter().filter(move |o| o.page == page)
}

/// The values of every option of one [`Config`], as TOML values (what the
/// file would say), for showing and comparing them.
#[derive(Debug, Clone, PartialEq)]
pub struct OptionValues {
    table: toml::Table,
    platform: Platform,
}

impl OptionValues {
    /// The values of `config` on `platform`.
    pub fn new(config: &Config, platform: Platform) -> OptionValues {
        let mut table = toml::Table::try_from(config).unwrap_or_default();
        // The theme rows show `theme` as the table they write.
        let (mode, light, dark) = theme_parts(config);
        let mut theme = toml::Table::new();
        theme.insert(
            "mode".to_owned(),
            toml::Value::String(mode.name().to_owned()),
        );
        theme.insert("light".to_owned(), toml::Value::String(light));
        theme.insert("dark".to_owned(), toml::Value::String(dark));
        table.insert("theme".to_owned(), toml::Value::Table(theme));
        // Modifiers serialize with Linux names; show this platform's.
        if let Some(toml::Value::Table(mouse)) = table.get_mut("mouse") {
            let mods = [
                ("url_modifier", config.mouse.url_modifier),
                ("move_pane_modifiers", config.mouse.move_pane_modifiers),
            ];
            for (key, mods) in mods {
                let value = toml::Value::String(modifiers_to_string(mods, platform));
                mouse.insert(key.to_owned(), value);
            }
        }
        // Layouts are read by the loader, not serialized: their names.
        if !config.layouts.is_empty() {
            let names = config
                .layouts
                .keys()
                .map(|name| (name.clone(), toml::Value::Table(toml::Table::new())));
            table.insert("layouts".to_owned(), toml::Value::Table(names.collect()));
        }
        OptionValues { table, platform }
    }

    /// The platform the values are for.
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// The value at a dotted path; `None` for an option that is unset.
    pub fn get(&self, path: &str) -> Option<&toml::Value> {
        let mut parts = path.split('.');
        let mut value = self.table.get(parts.next()?)?;
        for part in parts {
            value = value.as_table()?.get(part)?;
        }
        Some(value)
    }
}

/// Whether the default of the option written at `path` differs between
/// macOS and Linux (`font.family`, `font.size`, `mouse.copy_on_select` …).
/// A file shared by both keeps such a value even where it equals this
/// platform's default: the other platform's default is not the same.
pub fn default_differs_by_platform(path: &str) -> bool {
    static PATHS: OnceLock<Vec<&'static str>> = OnceLock::new();
    PATHS
        .get_or_init(|| {
            // Modifiers named alike, so they compare by value.
            let [a, b] =
                Platform::ALL.map(|p| OptionValues::new(&Config::default_for(p), Platform::Linux));
            OPTIONS
                .iter()
                .map(OptionInfo::write_path)
                .filter(|path| !same_value(a.get(path), b.get(path)))
                .collect()
        })
        .contains(&path)
}

/// Whether two option values are the same, comparing floats at the
/// precision the configuration keeps (`f32`), so `0.2` from the file
/// equals the default `0.2`.
pub fn same_value(a: Option<&toml::Value>, b: Option<&toml::Value>) -> bool {
    use toml::Value as V;
    match (a, b) {
        (None, None) => true,
        (Some(V::Float(x)), Some(V::Float(y))) => (*x as f32) == (*y as f32),
        (Some(V::Integer(i)), Some(V::Float(f))) | (Some(V::Float(f)), Some(V::Integer(i))) => {
            (*i as f32) == (*f as f32)
        }
        (Some(V::Array(x)), Some(V::Array(y))) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_value(Some(x), Some(y)))
        }
        (Some(V::Table(x)), Some(V::Table(y))) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| same_value(Some(v), y.get(k.as_str())))
        }
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// `theme` as the settings window shows it: the mode and the light and
/// dark themes, built-in ones by their display names. A single theme
/// (`theme = "Nord"`) is the theme of its own appearance in that mode,
/// with meltty's theme for the other: what the window writes in its place
/// when one of the three changes.
pub fn theme_parts(config: &Config) -> (ThemeMode, String, String) {
    match &config.theme {
        ThemeSetting::Single(name) => {
            let shown = theme_display_name(name);
            match single_theme_appearance(name, config) {
                ThemeAppearance::Light => (
                    ThemeMode::Light,
                    shown,
                    theme::DEFAULT_DARK_THEME.to_owned(),
                ),
                ThemeAppearance::Dark => (
                    ThemeMode::Dark,
                    theme::DEFAULT_LIGHT_THEME.to_owned(),
                    shown,
                ),
            }
        }
        ThemeSetting::ByAppearance { mode, light, dark } => {
            (*mode, theme_display_name(light), theme_display_name(dark))
        }
    }
}

/// Whether the theme `name` (`theme = "…"`, of `config` or about to be)
/// is light or dark: a built-in theme says, a theme file goes by its
/// background (of `config`, when it is its theme), else dark.
pub fn single_theme_appearance(name: &str, config: &Config) -> ThemeAppearance {
    if let Some(info) = theme::builtin_theme_info(name) {
        return info.appearance;
    }
    if config.theme == ThemeSetting::Single(name.to_owned()) {
        return ThemeAppearance::of_background(config.theme_colors.dark.background);
    }
    ThemeAppearance::Dark
}

/// The display name of the built-in theme `name` selects (`"Catppuccin
/// Mocha"` for `"catppuccin-mocha"`), else `name` (a theme file).
pub fn theme_display_name(name: &str) -> String {
    theme::builtin_theme_info(name)
        .map_or(name, |info| info.name)
        .to_owned()
}

/// Whether two `theme` names select the same theme.
pub fn same_theme(a: &str, b: &str) -> bool {
    match (theme::builtin_theme_info(a), theme::builtin_theme_info(b)) {
        (Some(a), Some(b)) => a.name == b.name,
        _ => a == b,
    }
}

/// A float as the configuration keeps it (`f32`), widened without the
/// binary noise of `f32 as f64`: `0.2f32` becomes `0.2`, not
/// `0.20000000298…`, so the file says what the user typed.
pub fn clean_float(v: f64) -> f64 {
    let short = (v as f32).to_string();
    short.parse().unwrap_or(v)
}

// ------------------------------------------------------------ the table

const CURSOR_STYLES: &[Choice] = &[
    choice("block", "Block"),
    choice("bar", "Bar"),
    choice("underline", "Underline"),
];

const UNFOCUSED_CURSORS: &[Choice] = &[
    choice("hollow", "Hollow block"),
    choice("unchanged", "Unchanged"),
    choice("hidden", "Hidden"),
];

const DECORATIONS: &[Choice] = &[
    choice("full", "Full title bar"),
    choice("unified", "Unified title row"),
    choice("transparent", "Transparent (macOS)"),
    choice("none", "None"),
];

const STARTUP_MODES: &[Choice] = &[
    choice("windowed", "Windowed"),
    choice("maximized", "Maximized"),
    choice("fullscreen", "Fullscreen"),
];

const TAB_VISIBILITY: &[Choice] = &[
    choice("auto", "With two or more tabs"),
    choice("always", "Always"),
    choice("never", "Never"),
];

const TAB_POSITIONS: &[Choice] = &[choice("top", "Top"), choice("bottom", "Bottom")];

const PANE_CWD: &[Choice] = &[
    choice("inherit", "The focused pane's directory"),
    choice("home", "The home directory"),
];

const PANE_HANDLES: &[Choice] = &[
    choice("corner", "A handle in the corner"),
    choice("title_bars", "Title bars"),
    choice("none", "None"),
];

const OSC52: &[Choice] = &[
    choice("copy", "Copy only"),
    choice("copy-paste", "Copy and paste (asks first)"),
    choice("none", "None"),
];

const CONFIRM_PASTE: &[Choice] = &[
    choice("always", "Any text with a line break"),
    choice("auto", "Unless bracketed paste is on"),
    choice("never", "Never"),
];

const BELLS: &[Choice] = &[
    choice("visual", "Flash the pane"),
    choice("audible", "Alert sound"),
    choice("none", "None"),
];

const THEME_MODES: &[Choice] = &[
    choice("system", "Follow the system"),
    choice("light", "Always light"),
    choice("dark", "Always dark"),
];

const OPTION_AS_ALT: &[Choice] = &[
    choice("none", "Neither (Option types characters)"),
    choice("left", "Left Option"),
    choice("right", "Right Option"),
    choice("both", "Both"),
];

/// A row of the table, positionally: path, page, section, title,
/// description, kind.
const fn row(
    path: &'static str,
    page: Page,
    section: &'static str,
    title: &'static str,
    description: &'static str,
    kind: OptionKind,
) -> OptionInfo {
    OptionInfo {
        path,
        page,
        section,
        title,
        description,
        kind,
    }
}

const fn float(min: f64, max: f64, step: f64) -> OptionKind {
    OptionKind::Float { min, max, step }
}

const fn int(min: i64, max: i64, step: i64) -> OptionKind {
    OptionKind::Int { min, max, step }
}

const fn text(empty_unsets: bool, placeholder: &'static str) -> OptionKind {
    OptionKind::Text {
        empty_unsets,
        placeholder,
    }
}

const COLOR: OptionKind = OptionKind::Color { optional: false };

use OptionKind::{Bool, Choice as Pick};
use Page::*;

const THEME: &str = "Theme";
const FONT: &str = "Font";
const CURSOR: &str = "Cursor";
const TERMINAL_COLORS: &str = "Terminal";
const NORMAL: &str = "ANSI colours";
const BRIGHT: &str = "Bright ANSI colours";
const TAB_BAR: &str = "Tab bar";
const SEARCH: &str = "Search";
const PROGRESS: &str = "Progress";
const PANE_TITLE: &str = "Pane titles";

// One row per line reads as a table.
#[rustfmt::skip]
const OPTIONS: &[OptionInfo] = &[
    // Appearance
    row("theme.mode", Appearance, THEME, "Mode", "Follow the system's light or dark appearance, or always use the light or the dark theme.", Pick(THEME_MODES)),
    row("theme.light", Appearance, THEME, "Light theme", "The theme for a light appearance; the Colours page overrides single colours of it.", OptionKind::Theme(ThemeAppearance::Light)),
    row("theme.dark", Appearance, THEME, "Dark theme", "The theme for a dark appearance; the Colours page overrides single colours of it.", OptionKind::Theme(ThemeAppearance::Dark)),
    row("font.family", Appearance, FONT, "Font family", "The terminal font; \"monospace\" is the system's monospace font.", OptionKind::FontFamily { optional: false }),
    row("font.size", Appearance, FONT, "Font size", "Size in points.", float(4.0, 256.0, 1.0)),
    row("font.line_height", Appearance, FONT, "Line height", "As a factor of the font's natural line height.", float(0.5, 3.0, 0.05)),
    row("font.cell_width", Appearance, FONT, "Cell width", "As a factor of the font's advance width.", float(0.5, 3.0, 0.05)),
    row("font.ligatures", Appearance, FONT, "Ligatures", "Programming ligatures (OpenType liga, clig, dlig and calt).", Bool),
    row("font.features", Appearance, FONT, "OpenType features", "Extra features, comma-separated: +ss01, -calt, cv01=2.", OptionKind::List { placeholder: "None" }),
    row("font.thicken", Appearance, FONT, "Thicken", "Draw glyphs with slightly heavier strokes.", Bool),
    row("font.builtin_box_drawing", Appearance, FONT, "Built-in box drawing", "Draw box drawing, block, braille and powerline characters to fit the cells exactly.", Bool),
    row("font.bold_family", Appearance, FONT, "Bold font", "Family for bold text; unset: the bold face of the font family.", OptionKind::FontFamily { optional: true }),
    row("font.italic_family", Appearance, FONT, "Italic font", "Family for italic text; unset: the italic face of the font family.", OptionKind::FontFamily { optional: true }),
    row("font.bold_italic_family", Appearance, FONT, "Bold italic font", "Family for bold italic text; unset: the bold italic face of the font family.", OptionKind::FontFamily { optional: true }),
    row("font.fallback", Appearance, FONT, "Fallback fonts", "Families tried in order for characters the font lacks, comma-separated.", OptionKind::List { placeholder: "Built-in fallbacks only" }),
    row("cursor.style", Appearance, CURSOR, "Cursor shape", "What a reset of the cursor (DECSCUSR) returns to.", Pick(CURSOR_STYLES)),
    row("cursor.blink", Appearance, CURSOR, "Blink", "Blink the cursor.", Bool),
    row("cursor.blink_interval_ms", Appearance, CURSOR, "Blink interval", "How long the cursor stays on, then off, in milliseconds.", int(100, 5000, 50)),
    row("cursor.unfocused", Appearance, CURSOR, "Without focus", "The cursor in a pane or window without the keyboard focus.", Pick(UNFOCUSED_CURSORS)),
    // Colours
    row("colors.foreground", Colors, TERMINAL_COLORS, "Text", "The default text colour.", COLOR),
    row("colors.background", Colors, TERMINAL_COLORS, "Background", "The default background colour.", COLOR),
    row("colors.cursor", Colors, TERMINAL_COLORS, "Cursor", "The cursor.", COLOR),
    row("colors.cursor_text", Colors, TERMINAL_COLORS, "Cursor text", "The character under a block cursor.", COLOR),
    row("colors.selection_background", Colors, TERMINAL_COLORS, "Selection", "The background of selected text.", COLOR),
    row("colors.selection_foreground", Colors, TERMINAL_COLORS, "Selection text", "Selected text; unset: the text keeps its own colour.", OptionKind::Color { optional: true }),
    row("colors.divider", Colors, TERMINAL_COLORS, "Divider", "The line between split panes.", COLOR),
    row("colors.minimum_contrast", Colors, TERMINAL_COLORS, "Minimum contrast", "Raise text to at least this WCAG contrast ratio; 4.5 is AA, 1 is off.", float(1.0, 21.0, 0.5)),
    row("colors.indexed", Colors, TERMINAL_COLORS, "Palette entries 16–255", "Overrides of the 256-colour palette, by index.", OptionKind::Table),
    row("colors.normal.black", Colors, NORMAL, "Black", "ANSI colour 0.", COLOR),
    row("colors.normal.red", Colors, NORMAL, "Red", "ANSI colour 1.", COLOR),
    row("colors.normal.green", Colors, NORMAL, "Green", "ANSI colour 2.", COLOR),
    row("colors.normal.yellow", Colors, NORMAL, "Yellow", "ANSI colour 3.", COLOR),
    row("colors.normal.blue", Colors, NORMAL, "Blue", "ANSI colour 4.", COLOR),
    row("colors.normal.magenta", Colors, NORMAL, "Magenta", "ANSI colour 5.", COLOR),
    row("colors.normal.cyan", Colors, NORMAL, "Cyan", "ANSI colour 6.", COLOR),
    row("colors.normal.white", Colors, NORMAL, "White", "ANSI colour 7.", COLOR),
    row("colors.bright.black", Colors, BRIGHT, "Bright black", "ANSI colour 8.", COLOR),
    row("colors.bright.red", Colors, BRIGHT, "Bright red", "ANSI colour 9.", COLOR),
    row("colors.bright.green", Colors, BRIGHT, "Bright green", "ANSI colour 10.", COLOR),
    row("colors.bright.yellow", Colors, BRIGHT, "Bright yellow", "ANSI colour 11.", COLOR),
    row("colors.bright.blue", Colors, BRIGHT, "Bright blue", "ANSI colour 12.", COLOR),
    row("colors.bright.magenta", Colors, BRIGHT, "Bright magenta", "ANSI colour 13.", COLOR),
    row("colors.bright.cyan", Colors, BRIGHT, "Bright cyan", "ANSI colour 14.", COLOR),
    row("colors.bright.white", Colors, BRIGHT, "Bright white", "ANSI colour 15.", COLOR),
    row("colors.tab_bar.background", Colors, TAB_BAR, "Bar", "The tab bar and inactive tabs.", COLOR),
    row("colors.tab_bar.foreground", Colors, TAB_BAR, "Titles", "The titles of inactive tabs.", COLOR),
    row("colors.tab_bar.active_background", Colors, TAB_BAR, "Active tab", "The active tab.", COLOR),
    row("colors.tab_bar.active_foreground", Colors, TAB_BAR, "Active title", "The title of the active tab.", COLOR),
    row("colors.search.match_foreground", Colors, SEARCH, "Match text", "The text of search matches.", COLOR),
    row("colors.search.match_background", Colors, SEARCH, "Match", "The background of search matches.", COLOR),
    row("colors.search.current_foreground", Colors, SEARCH, "Current match text", "The text of the current match.", COLOR),
    row("colors.search.current_background", Colors, SEARCH, "Current match", "The background of the current match.", COLOR),
    row("colors.progress.normal", Colors, PROGRESS, "Progress", "Normal and indeterminate progress bars, and the mark of a watched pane that printed or fell silent out of sight.", COLOR),
    row("colors.progress.error", Colors, PROGRESS, "Error", "Progress in the error state.", COLOR),
    row("colors.progress.paused", Colors, PROGRESS, "Paused", "Paused progress, the outline of broadcast panes and the bell mark on tabs.", COLOR),
    row("colors.pane_title.active_foreground", Colors, PANE_TITLE, "Focused text", "The focused pane's title (Terminator's transmit).", COLOR),
    row("colors.pane_title.active_background", Colors, PANE_TITLE, "Focused", "The focused pane's title bar or handle.", COLOR),
    row("colors.pane_title.receiving_foreground", Colors, PANE_TITLE, "Receiving text", "The titles of panes that get broadcast input.", COLOR),
    row("colors.pane_title.receiving_background", Colors, PANE_TITLE, "Receiving", "The title bars or handles of panes that get broadcast input.", COLOR),
    row("colors.pane_title.inactive_foreground", Colors, PANE_TITLE, "Other text", "The titles of the other panes.", COLOR),
    row("colors.pane_title.inactive_background", Colors, PANE_TITLE, "Other", "The title bars or handles of the other panes.", COLOR),
    // Window
    row("window.padding.x", Window, "Layout", "Horizontal padding", "Space left and right of the text, in points.", OptionKind::Padding(Axis::X)),
    row("window.padding.y", Window, "Layout", "Vertical padding", "Space above and below the text, in points.", OptionKind::Padding(Axis::Y)),
    row("window.decorations", Window, "Layout", "Title bar", "The system title bar, one row with the tabs, a transparent one or none.", Pick(DECORATIONS)),
    row("window.menu_button", Window, "Layout", "Menu button", "A button in the title row that opens the menus: every action, by topic. Without that row, the context menu ends with them (Linux).", Bool),
    row("window.opacity", Window, "Layout", "Background opacity", "0 is transparent, 1 opaque; text stays opaque.", float(0.0, 1.0, 0.05)),
    row("window.blur", Window, "Layout", "Blur", "Blur what is behind a translucent window (macOS only).", Bool),
    row("window.columns", Window, "New windows", "Columns", "The width of a new window, in cells.", int(10, 1000, 1)),
    row("window.lines", Window, "New windows", "Lines", "The height of a new window, in cells.", int(2, 1000, 1)),
    row("window.startup_mode", Window, "New windows", "Open as", "How new windows open.", Pick(STARTUP_MODES)),
    row("window.confirm_close", Window, "Closing", "Confirm close", "Ask before closing a window, tab or pane whose shell runs another program.", Bool),
    row("window.undo_close_seconds", Window, "Closing", "Undo close", "Seconds a closed pane or tab keeps running, hidden, for undo_close; 0 ends it at once.", int(0, 3600, 1)),
    row("window.restore_session", Window, "Closing", "Restore windows", "Open the windows, tabs, splits and directories of the last session at launch.", Bool),
    row("layouts", Window, "Layouts", "Layouts", "Named windows, tabs and splits with what each pane runs, that meltty --layout NAME and Open Layout… open and Save Layout As… writes.", OptionKind::Table),
    // Tabs
    row("tabs.visibility", Tabs, "Tab bar", "Show the tab bar", "Tabs work from the keyboard either way.", Pick(TAB_VISIBILITY)),
    row("tabs.position", Tabs, "Tab bar", "Position", "Above or below the panes.", Pick(TAB_POSITIONS)),
    row("tabs.show_progress", Tabs, "Tab bar", "Progress", "Show the progress programs report (OSC 9;4) on their tab.", Bool),
    row("tabs.show_shortcuts", Tabs, "Tab bar", "Shortcuts", "Show the key that goes to each of the first nine tabs, dimmed.", Bool),
    // Panes
    row("panes.divider_width", Panes, "Panes", "Divider width", "The line between split panes, in points.", float(0.0, 50.0, 0.5)),
    row("panes.dim_inactive", Panes, "Panes", "Dim inactive panes", "0 not at all, 1 black.", float(0.0, 1.0, 0.05)),
    row("panes.focus_follows_mouse", Panes, "Panes", "Focus follows mouse", "Focus the pane under the pointer without clicking.", Bool),
    row("panes.cwd", Panes, "Panes", "Working directory", "Where new panes, tabs and windows start.", Pick(PANE_CWD)),
    row("panes.handles", Panes, "Panes", "Handles", "What a pane is grabbed by to drag it somewhere else.", Pick(PANE_HANDLES)),
    // Terminal
    row("terminal.shell", Terminal, "Shell", "Shell", "The program to run; unset: your login shell.", text(true, "Login shell")),
    row("terminal.shell_args", Terminal, "Shell", "Arguments", "Arguments for the shell above, comma-separated; quote one with a comma: \"a,b\".", OptionKind::List { placeholder: "None" }),
    row("terminal.working_directory", Terminal, "Shell", "Start in", "The directory the first shell of a window starts in.", text(true, "Home directory")),
    row("terminal.env", Terminal, "Shell", "Environment", "Extra environment variables for the shell.", OptionKind::Table),
    row("terminal.scrollback_lines", Terminal, "Behaviour", "Scrollback", "Lines of scrollback per pane.", int(0, 1_000_000, 1000)),
    row("terminal.scrollback_pager", Terminal, "Behaviour", "Scrollback pager", "The program open_scrollback shows the scrollback in, comma-separated with its arguments; {file} is the file, else it goes last.", OptionKind::List { placeholder: "less, -R, +G" }),
    row("terminal.confirm_paste", Terminal, "Behaviour", "Confirm paste", "When to ask before pasting: line breaks run commands, control characters act as keys.", Pick(CONFIRM_PASTE)),
    row("terminal.osc52", Terminal, "Behaviour", "Clipboard access", "What programs may do with the clipboard (OSC 52).", Pick(OSC52)),
    row("terminal.timestamps_format", Terminal, "Behaviour", "Timestamp format", "How toggle_timestamps writes the time of a line, as for strftime; unset: %H:%M:%S.", text(true, "%H:%M:%S")),
    row("find.copy_on_find", Terminal, "Search", "Copy on find", "Copy the match you choose in a search (Enter, the arrows, Tab growing it; Enter in find in all panes) to the clipboard. Never as you type, never on Escape.", Bool),
    row("quick_select.alphabet", Terminal, "Quick select", "Hint letters", "The letters of quick select's hints (2 to 26 different ones, a to z), the first ones for the matches nearest the cursor.", text(false, "asdfghjklqwertyuiopzxcvbnm")),
    row("quick_select.patterns", Terminal, "Quick select", "Patterns", "More things to pick, as regular expressions, comma-separated; quote one with a comma: \"\\d{2,5}\" (and write \\\\ for a backslash in quotes). With a capture group, its first group is picked.", OptionKind::List { placeholder: "None" }),
    // Mouse
    row("mouse.hide_while_typing", Mouse, "Mouse", "Hide while typing", "Hide the pointer while typing; it comes back when moved.", Bool),
    row("mouse.copy_on_select", Mouse, "Mouse", "Copy on select", "Copy selected text to the clipboard right away.", Bool),
    row("mouse.url_modifier", Mouse, "Mouse", "Open links with", "Modifiers to hold when clicking a link, joined by +; none: a plain click.", OptionKind::Modifiers),
    row("links.editor", Mouse, "Mouse", "Editor", "The editor that opens a file at a line (cmd+click on path:line, Open in Editor): comma-separated, with {file}, {line} and {column} in its arguments. Unset: $VISUAL, $EDITOR, else VS Code, Zed, Sublime Text or vim if found.", OptionKind::List { placeholder: "Automatic" }),
    row("mouse.move_pane_modifiers", Mouse, "Mouse", "Move panes with", "Modifiers to hold while dragging a pane to move it, joined by +; none: off.", OptionKind::Modifiers),
    row("mouse.word_separators", Mouse, "Mouse", "Word separators", "Characters that end a word for double-click selection, besides spaces.", text(false, "Only spaces")),
    row("mouse.scroll_multiplier", Mouse, "Mouse", "Scroll speed", "A multiplier for wheel and trackpad scrolling.", float(0.01, 100.0, 0.1)),
    row("context_menu.search_url", Mouse, "Context menu", "Web search", "The context menu's Search the Web: a URL with {query} where the selection goes.", text(false, "")),
    row("context_menu.actions", Mouse, "Context menu", "Actions", "Items of your own that run a program on what was clicked, never through a shell.", OptionKind::Table),
    // Keyboard
    row("macos.option_as_alt", Keyboard, "Keyboard", "Option as Alt", "Which Option keys send Alt instead of typing characters (macOS only).", Pick(OPTION_AS_ALT)),
    row("hotkey", Keyboard, "Keyboard", "Global hotkey", "Shows and hides meltty from any app (macOS and X11).", OptionKind::KeyCombo),
    row("keybindings_inherit_defaults", Keyboard, "Keyboard", "Default keybindings", "Start from the platform's default keybindings; off: only your own.", Bool),
    // Notifications & Bell
    row("terminal.bell", Notifications, "Bell", "Bell", "What the bell (BEL) does.", Pick(BELLS)),
    row("terminal.notifications", Notifications, "Notifications", "Desktop notifications", "Show the notifications programs ask for (OSC 9, 99, 777).", Bool),
    row("terminal.notify_command_after_ms", Notifications, "Notifications", "Long commands", "Notify when a command that ran this many milliseconds ends in the background; 0 is off.", int(0, 86_400_000, 1000)),
    row("terminal.silence_seconds", Notifications, "Notifications", "Silence after", "Seconds without output after which a pane watched for silence (Watch for Silence) notifies.", int(1, 86_400, 5)),
    // Shell integration
    row("terminal.shell_integration", ShellIntegration, "Shell integration", "Shell integration", "Load meltty's integration into zsh, bash and fish: prompt marks, exit status, directory.", Bool),
    row("terminal.prompt_marks", ShellIntegration, "Shell integration", "Prompt marks", "Mark prompts in the left padding, red after a failed command.", Bool),
    // Advanced
    row("terminal.term", Advanced, "Terminal", "TERM", "The terminal type programs see.", text(false, "xterm-256color")),
    row("terminal.grapheme_clustering", Advanced, "Terminal", "Grapheme clusters", "Treat emoji sequences and combining marks as one character.", Bool),
    row("terminal.image_memory_limit_mb", Advanced, "Terminal", "Image memory", "Megabytes of images per pane (kitty, iTerm2, sixel); 0 turns images off.", int(0, 65_536, 32)),
    row("triggers", Advanced, "Triggers", "Triggers", "Regular expressions run on the output: highlight, notify or ring the bell.", OptionKind::Table),
    // Keybindings
    row("keybindings", Keybindings, "Keybindings", "Keybindings", "Key combos and what they do.", OptionKind::Keybindings),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys;
    use crate::load::parse_for;

    #[test]
    fn every_option_of_the_schema_is_in_the_settings_window() {
        let paths: Vec<&str> = OPTIONS.iter().map(|o| o.path).collect();
        for option in keys::option_paths() {
            assert!(
                paths.contains(&option.as_str()),
                "`{option}` has no row in the settings window (options.rs)"
            );
        }
        let known = keys::option_paths();
        for path in &paths {
            assert!(
                known.iter().any(|k| k == path),
                "`{path}` in options.rs is not an option of the schema"
            );
        }
        let mut unique = paths.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), paths.len(), "an option is listed twice");
    }

    #[test]
    fn rows_are_grouped_by_page_and_section() {
        let mut seen: Vec<(Page, &str)> = Vec::new();
        for o in OPTIONS {
            let group = (o.page, o.section);
            if seen.last() != Some(&group) {
                assert!(!seen.contains(&group), "{} splits its section", o.path);
                seen.push(group);
            }
            assert!(
                !o.title.is_empty() && !o.description.is_empty(),
                "{}",
                o.path
            );
            assert!(!o.description.contains('\n'), "{}: one line", o.path);
        }
        let pages: Vec<Page> = OPTIONS.iter().map(|o| o.page).collect();
        assert!(
            pages.windows(2).all(|w| w[0] <= w[1]),
            "pages in sidebar order"
        );
        for page in Page::ALL {
            assert!(page_options(page).next().is_some(), "{page} is empty");
        }
    }

    /// Whether setting `path` to `value` (TOML) loads without a problem
    /// for that option.
    fn accepted(path: &str, value: &str) -> bool {
        let (table, key) = path.rsplit_once('.').unwrap_or(("", path));
        let src = if table.is_empty() {
            format!("{key} = {value}\n")
        } else {
            format!("[{table}]\n{key} = {value}\n")
        };
        let loaded = parse_for(&src, Platform::Linux).expect("valid TOML");
        loaded.diagnostics.is_empty()
    }

    #[test]
    fn ranges_match_the_schema() {
        for o in OPTIONS {
            match o.kind {
                OptionKind::Float { min, max, step } => {
                    assert!(step > 0.0 && step <= max - min, "{}", o.path);
                    assert!(accepted(o.path, &format!("{min:?}")), "{}: {min}", o.path);
                    assert!(accepted(o.path, &format!("{max:?}")), "{}: {max}", o.path);
                    let below = min - (max - min).max(1.0) * 0.001;
                    let above = max + (max - min).max(1.0) * 0.001;
                    assert!(
                        !accepted(o.path, &format!("{below:?}")),
                        "{}: {below}",
                        o.path
                    );
                    assert!(
                        !accepted(o.path, &format!("{above:?}")),
                        "{}: {above}",
                        o.path
                    );
                }
                OptionKind::Int { min, max, step } => {
                    assert!(step > 0 && step <= max - min, "{}", o.path);
                    assert!(accepted(o.path, &min.to_string()), "{}: {min}", o.path);
                    assert!(accepted(o.path, &max.to_string()), "{}: {max}", o.path);
                    assert!(!accepted(o.path, &(min - 1).to_string()), "{}", o.path);
                    assert!(!accepted(o.path, &(max + 1).to_string()), "{}", o.path);
                }
                OptionKind::Padding(_) => {
                    assert!(accepted("window.padding", "{ x = 0, y = 1000 }"));
                    assert!(!accepted("window.padding", "{ x = 0, y = 1001 }"));
                }
                _ => {}
            }
        }
    }

    #[test]
    fn choices_match_the_schema() {
        for platform in Platform::ALL {
            let defaults = OptionValues::new(&Config::default_for(platform), platform);
            for o in OPTIONS {
                let OptionKind::Choice(choices) = o.kind else {
                    continue;
                };
                for c in choices {
                    assert!(
                        accepted(o.path, &format!("{:?}", c.value)),
                        "{}: {}",
                        o.path,
                        c.value
                    );
                }
                assert!(!accepted(o.path, "\"bogus\""), "{}", o.path);
                let default = defaults.get(o.path).and_then(|v| v.as_str());
                assert!(
                    choices.iter().any(|c| Some(c.value) == default),
                    "{}: the default {default:?} is not a choice",
                    o.path
                );
            }
        }
    }

    #[test]
    fn values_come_from_the_config() {
        let mut config = Config::default_for(Platform::MacOs);
        config.window.opacity = 0.2;
        let values = OptionValues::new(&config, Platform::MacOs);
        assert_eq!(values.platform(), Platform::MacOs);
        let opacity = values.get("window.opacity").cloned();
        assert!(same_value(opacity.as_ref(), Some(&toml::Value::Float(0.2))));
        assert!(!same_value(
            opacity.as_ref(),
            Some(&toml::Value::Float(0.3))
        ));
        assert_eq!(
            values.get("mouse.url_modifier"),
            Some(&toml::Value::String("cmd".into())),
            "this platform's modifier names"
        );
        assert_eq!(values.get("colors.selection_foreground"), None, "unset");
        assert_eq!(
            values.get("window.padding.x"),
            Some(&toml::Value::Float(6.0))
        );
        assert_eq!(values.get("nope.nothing"), None);
        assert_eq!(values.get("layouts"), None, "no layouts");
        let loaded = parse_for(
            "[layouts.a]\ntabs = [{}]\n[layouts.b]\ntabs = [{}]\n",
            Platform::Linux,
        );
        let values = OptionValues::new(&loaded.unwrap().config, Platform::Linux);
        let names = values.get("layouts").and_then(toml::Value::as_table);
        let names = names.map(|t| t.keys().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(names, Some(vec!["a", "b"]));
    }

    #[test]
    fn some_defaults_differ_by_platform() {
        let differ: Vec<&str> = OPTIONS
            .iter()
            .map(OptionInfo::write_path)
            .filter(|p| default_differs_by_platform(p))
            .collect();
        assert_eq!(
            differ,
            [
                "font.family",
                "font.size",
                "tabs.show_shortcuts",
                "mouse.copy_on_select",
                "mouse.url_modifier",
                "mouse.move_pane_modifiers"
            ]
        );
    }
    #[test]
    fn the_theme_shows_as_a_mode_and_two_themes() {
        let theme = |src: &str| {
            let config = parse_for(src, Platform::Linux).unwrap().config;
            let values = OptionValues::new(&config, Platform::Linux);
            ["theme.mode", "theme.light", "theme.dark"].map(|p| {
                values
                    .get(p)
                    .and_then(toml::Value::as_str)
                    .unwrap()
                    .to_owned()
            })
        };
        assert_eq!(theme(""), ["system", "meltty Light", "meltty Dark"]);
        assert_eq!(
            theme("theme = \"nord\""),
            ["dark", "meltty Light", "Nord"],
            "a dark theme alone is the dark one, always"
        );
        assert_eq!(
            theme("theme = \"catppuccin-latte\""),
            ["light", "Catppuccin Latte", "meltty Dark"]
        );
        assert_eq!(
            theme("theme = { dark = \"Dracula\" }"),
            ["system", "meltty Light", "Dracula"]
        );
        assert_eq!(
            theme("[theme]\nmode = \"light\"\nlight = \"tokyo-night-day\""),
            ["light", "Tokyo Night Day", "meltty Dark"]
        );
        assert!(same_theme("meltty-dark", "meltty Dark"));
        assert!(!same_theme("Nord", "Nordfox"));
        assert!(same_theme("Ember", "Ember"), "theme files by name");
        assert_eq!(theme_display_name("Ember"), "Ember");
    }

    #[test]
    fn same_value_compares_at_config_precision() {
        use toml::Value as V;
        assert!(same_value(
            Some(&V::Float(0.2f32 as f64)),
            Some(&V::Float(0.2))
        ));
        assert!(same_value(Some(&V::Integer(1)), Some(&V::Float(1.0))));
        assert!(same_value(None, None));
        assert!(!same_value(None, Some(&V::Boolean(false))));
        assert!(!same_value(
            Some(&V::String("a".into())),
            Some(&V::String("b".into()))
        ));
        assert_eq!(clean_float(0.2f32 as f64), 0.2);
        assert_eq!(clean_float(13.0), 13.0);
    }

    #[test]
    fn search_matches_titles_descriptions_and_keys() {
        let opacity = option("window.opacity").unwrap();
        assert!(opacity.matches("opacity"));
        assert!(opacity.matches("BACKGROUND opac"));
        assert!(opacity.matches("window.opacity"));
        assert!(opacity.matches("transparent"), "the description");
        assert!(!opacity.matches("opacity font"));
        assert!(option("font.size").unwrap().matches("appearance size"));
    }

    #[test]
    fn pages_by_name() {
        for page in Page::ALL {
            assert_eq!(Page::from_name(page.slug()), Some(page));
            assert_eq!(Page::from_name(&page.title().to_uppercase()), Some(page));
        }
        assert_eq!(Page::from_name("colours"), Some(Page::Colors));
        assert_eq!(Page::from_name("nope"), None);
    }
}
