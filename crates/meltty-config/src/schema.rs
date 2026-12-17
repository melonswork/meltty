//! The configuration schema: every option, its type, range and default.
//!
//! Build a [`Config`] with [`crate::load()`] or [`crate::parse()`]; those merge
//! the user's file over [`Config::default_for`], report problems and
//! resolve keybindings. Deserializing these types directly skips all of
//! that.
//!
//! Lengths are in logical pixels (scaled by the window's scale factor),
//! font sizes in points, durations in milliseconds.

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::path::PathBuf;
use std::str::FromStr;

use meltty_input::{KeyCombo, Modifiers, PasteDanger, paste_danger};
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::color::Rgb;
use crate::keybindings::Keybindings;
use crate::layouts::Layout;
use crate::platform::Platform;
use crate::theme::{self, Appearance, ThemeColors, ThemeSetting};

/// The whole configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// The colour theme: one, or a light and a dark one (see
    /// [`theme::builtin_themes`]). `[colors]` overrides single colours of
    /// it.
    pub theme: ThemeSetting,
    /// Whether `[keybindings]` extends the platform defaults (`true`) or
    /// replaces them entirely (`false`).
    pub keybindings_inherit_defaults: bool,
    /// Fonts.
    pub font: FontConfig,
    /// Windows.
    pub window: WindowConfig,
    /// The tab bar.
    pub tabs: TabsConfig,
    /// Split panes.
    pub panes: PanesConfig,
    /// The colours in effect: the theme's for the current appearance with
    /// `[colors]` applied (see [`Config::set_system_appearance`]).
    pub colors: Colors,
    /// The text cursor.
    pub cursor: CursorConfig,
    /// The shell and terminal emulation.
    pub terminal: TerminalConfig,
    /// Mouse and selection.
    pub mouse: MouseConfig,
    /// Searching.
    pub find: FindConfig,
    /// Opening files and links.
    pub links: LinksConfig,
    /// The context menu.
    pub context_menu: ContextMenuConfig,
    /// Quick select: picking text on the screen by its hint.
    pub quick_select: QuickSelectConfig,
    /// macOS-only options.
    pub macos: MacosConfig,
    /// A global key combo that shows and hides meltty from any app
    /// (`"ctrl+grave"`); empty is none.
    #[serde(deserialize_with = "hotkey")]
    pub hotkey: String,
    /// Regular expressions run on every line of output (`[[triggers]]`).
    #[serde(deserialize_with = "triggers")]
    pub triggers: Vec<Trigger>,
    /// Named layouts (`[layouts.NAME]`), by name. Filled in by the
    /// loader, which leaves out the ones that are not valid.
    #[serde(skip)]
    pub layouts: BTreeMap<String, Layout>,
    /// The names of the layouts in the file that are not valid, left out
    /// of `layouts`: Save Layout As… replaces one only on a second
    /// Enter, as it does a valid one. Filled in by the loader.
    #[serde(skip)]
    pub invalid_layouts: Vec<String>,
    /// The effective keybinding table: defaults (if inherited) plus the
    /// user's `[keybindings]`. Filled in by the loader.
    #[serde(skip)]
    pub keybindings: Keybindings,
    /// The colours for a light and for a dark appearance, `[colors]`
    /// applied; [`Config::colors`] is one of them. Filled in by the
    /// loader.
    #[serde(skip)]
    pub theme_colors: ThemeColors,
}

impl Config {
    /// The defaults for `platform`.
    pub fn default_for(platform: Platform) -> Config {
        Config {
            theme: ThemeSetting::default(),
            keybindings_inherit_defaults: true,
            font: FontConfig::default_for(platform),
            window: WindowConfig::default(),
            tabs: TabsConfig::default_for(platform),
            panes: PanesConfig::default(),
            colors: Colors::default(),
            cursor: CursorConfig::default(),
            terminal: TerminalConfig::default(),
            mouse: MouseConfig::default_for(platform),
            find: FindConfig::default(),
            links: LinksConfig::default(),
            context_menu: ContextMenuConfig::default(),
            quick_select: QuickSelectConfig::default(),
            macos: MacosConfig::default(),
            hotkey: String::new(),
            triggers: Vec::new(),
            layouts: BTreeMap::new(),
            invalid_layouts: Vec::new(),
            keybindings: Keybindings::defaults(platform),
            theme_colors: ThemeColors::default(),
        }
    }

    /// Use the colours for the system appearance `system`: they change
    /// when `theme` follows the system (`mode = "system"`). A loaded config
    /// starts with the dark appearance's.
    pub fn set_system_appearance(&mut self, system: Appearance) {
        let appearance = self.theme.appearance(system);
        self.colors = self.theme_colors.get(appearance).clone();
    }
}

impl Default for Config {
    /// The defaults for [`Platform::current`].
    fn default() -> Config {
        Config::default_for(Platform::current())
    }
}

// ---------------------------------------------------------------- font

/// `[font]`: fonts and glyph metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FontConfig {
    /// Primary font family. `"monospace"` means the system's default
    /// monospace font.
    #[serde(deserialize_with = "nonempty_string")]
    pub family: String,
    /// Family for bold text; `None` uses the bold face of `family`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold_family: Option<String>,
    /// Family for italic text; `None` uses the italic face of `family`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic_family: Option<String>,
    /// Family for bold italic text; `None` uses the bold italic face of
    /// `family`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold_italic_family: Option<String>,
    /// Size in points, [`MIN_FONT_SIZE`] to [`MAX_FONT_SIZE`].
    #[serde(deserialize_with = "font_size")]
    pub size: f32,
    /// Families tried, in order, for characters the primary font lacks,
    /// before the platform's emoji/symbol/CJK fallbacks.
    pub fallback: Vec<String>,
    /// Programming ligatures (`liga`, `calt`). `false` turns off `liga`,
    /// `clig`, `dlig` and `calt`.
    pub ligatures: bool,
    /// Extra OpenType features, applied after `ligatures`.
    pub features: Vec<FontFeature>,
    /// Line height as a factor of the font's natural height, 0.5 to 3.
    #[serde(deserialize_with = "cell_factor")]
    pub line_height: f32,
    /// Cell width as a factor of the font's advance width, 0.5 to 3.
    #[serde(deserialize_with = "cell_factor")]
    pub cell_width: f32,
    /// Draw glyphs with slightly heavier strokes.
    pub thicken: bool,
    /// Draw box drawing, block, braille and powerline glyphs procedurally
    /// so they connect seamlessly, instead of using the font's glyphs.
    pub builtin_box_drawing: bool,
}

impl FontConfig {
    /// The defaults for `platform`: Menlo 13 pt on macOS, the system
    /// monospace font at 11 pt on Linux.
    pub fn default_for(platform: Platform) -> FontConfig {
        let (family, size) = match platform {
            Platform::MacOs => ("Menlo", 13.0),
            Platform::Linux => ("monospace", 11.0),
        };
        FontConfig {
            family: family.to_owned(),
            bold_family: None,
            italic_family: None,
            bold_italic_family: None,
            size,
            fallback: Vec::new(),
            ligatures: true,
            features: Vec::new(),
            line_height: 1.0,
            cell_width: 1.0,
            thicken: false,
            builtin_box_drawing: true,
        }
    }
}

impl Default for FontConfig {
    fn default() -> FontConfig {
        FontConfig::default_for(Platform::current())
    }
}

/// An OpenType feature setting, written `"+liga"` (on), `"-calt"` (off),
/// `"ss01"` (on) or `"cv01=2"` (a value).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontFeature {
    /// The four-character feature tag, such as `*b"liga"`.
    pub tag: [u8; 4],
    /// The feature value: 0 is off, 1 is on, higher values pick
    /// alternates.
    pub value: u16,
}

impl FontFeature {
    /// The tag as text.
    pub fn tag_str(&self) -> &str {
        // Invariant: tags are validated as printable ASCII when parsed.
        std::str::from_utf8(&self.tag).unwrap_or("????")
    }
}

/// Error from parsing a [`FontFeature`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid font feature `{0}`, expected a 4-letter OpenType tag such as \"+liga\", \
     \"-calt\", \"ss01\" or \"cv01=2\""
)]
pub struct ParseFontFeatureError(pub String);

impl FromStr for FontFeature {
    type Err = ParseFontFeatureError;

    fn from_str(s: &str) -> Result<FontFeature, ParseFontFeatureError> {
        let err = || ParseFontFeatureError(s.to_owned());
        let s = s.trim();
        let (tag, value) = if let Some(tag) = s.strip_prefix('+') {
            (tag, 1)
        } else if let Some(tag) = s.strip_prefix('-') {
            (tag, 0)
        } else if let Some((tag, value)) = s.split_once('=') {
            (tag.trim(), value.trim().parse().map_err(|_| err())?)
        } else {
            (s, 1)
        };
        let tag: [u8; 4] = tag.as_bytes().try_into().map_err(|_| err())?;
        if !tag.iter().all(|b| (0x20..=0x7e).contains(b)) {
            return Err(err());
        }
        Ok(FontFeature { tag, value })
    }
}

impl fmt::Display for FontFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.value {
            0 => write!(f, "-{}", self.tag_str()),
            1 => write!(f, "+{}", self.tag_str()),
            v => write!(f, "{}={v}", self.tag_str()),
        }
    }
}

impl Serialize for FontFeature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for FontFeature {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<FontFeature, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(de::Error::custom)
    }
}

// ---------------------------------------------------------------- window

/// `[window]`: window size, look and behaviour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowConfig {
    /// Space between the window edge and the terminal grid, logical px.
    pub padding: Padding,
    /// Background opacity, 0 (fully transparent) to 1. Text stays opaque.
    #[serde(deserialize_with = "unit_interval")]
    pub opacity: f32,
    /// Blur what is behind a translucent window (macOS only).
    pub blur: bool,
    /// Title bar and border style.
    pub decorations: Decorations,
    /// A button in the unified title row that opens the menus, or
    /// without that row the context menu's last item (Linux; macOS has
    /// the menu bar).
    pub menu_button: bool,
    /// Width of a new window, in cells.
    #[serde(deserialize_with = "window_columns")]
    pub columns: u16,
    /// Height of a new window, in cells.
    #[serde(deserialize_with = "window_lines")]
    pub lines: u16,
    /// How new windows open.
    pub startup_mode: StartupMode,
    /// Ask before closing a window, tab or pane whose shell is running
    /// another program.
    pub confirm_close: bool,
    /// Seconds a closed pane or tab stays alive, hidden, for
    /// `undo_close`; 0 hangs up its programs at once.
    #[serde(deserialize_with = "undo_close_seconds")]
    pub undo_close_seconds: u32,
    /// Save the windows, tabs, splits and directories, and open them
    /// again at the next launch.
    pub restore_session: bool,
}

impl Default for WindowConfig {
    /// The defaults, the same on macOS and Linux: windows have the
    /// unified title row, the title bar and the tab bar in one row, so
    /// two or more tabs cost one row of chrome. On macOS the system draws
    /// its buttons in the row; on Linux meltty draws the row in place of
    /// the window manager's decorations (moving, edge resizes and
    /// maximising go through the window manager's own requests, which
    /// X11 window managers, Wayland compositors and tiling ones serve).
    /// `full` keeps the window manager's title bar.
    fn default() -> WindowConfig {
        WindowConfig {
            padding: Padding { x: 6.0, y: 4.0 },
            opacity: 1.0,
            blur: false,
            decorations: Decorations::Unified,
            menu_button: true,
            columns: 100,
            lines: 30,
            startup_mode: StartupMode::Windowed,
            confirm_close: true,
            undo_close_seconds: 5,
            restore_session: true,
        }
    }
}

/// Window padding in logical pixels. Written `{ x = 6, y = 4 }` or as one
/// number for both (`padding = 8`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Padding {
    /// Left and right padding.
    pub x: f32,
    /// Top and bottom padding.
    pub y: f32,
}

const MAX_PADDING: f64 = 1000.0;

fn padding_value<E: de::Error>(v: f64) -> Result<f32, E> {
    if (0.0..=MAX_PADDING).contains(&v) {
        Ok(v as f32)
    } else {
        Err(E::custom(format_args!(
            "padding {v} out of range, expected 0 to {MAX_PADDING}"
        )))
    }
}

impl<'de> Deserialize<'de> for Padding {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Padding, D::Error> {
        struct PaddingVisitor;

        impl<'de> Visitor<'de> for PaddingVisitor {
            type Value = Padding;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a number or a table { x = …, y = … }")
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Padding, E> {
                self.visit_f64(v as f64)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Padding, E> {
                self.visit_f64(v as f64)
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Padding, E> {
                let p = padding_value(v)?;
                Ok(Padding { x: p, y: p })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Padding, A::Error> {
                let (mut x, mut y) = (None, None);
                while let Some(key) = map.next_key::<String>()? {
                    let slot = match key.as_str() {
                        "x" => &mut x,
                        "y" => &mut y,
                        // Ignored like unknown keys anywhere else, so the
                        // loader can warn about it.
                        _ => {
                            map.next_value::<de::IgnoredAny>()?;
                            continue;
                        }
                    };
                    *slot = Some(padding_value(map.next_value::<f64>()?)?);
                }
                match (x, y) {
                    (Some(x), Some(y)) => Ok(Padding { x, y }),
                    (None, _) => Err(de::Error::missing_field("x")),
                    (_, None) => Err(de::Error::missing_field("y")),
                }
            }
        }

        deserializer.deserialize_any(PaddingVisitor)
    }
}

// ----------------------------------------------------------------- hotkey

/// An empty string, or a key combo with a modifier (or a function key
/// alone): a global hotkey must not take a key away from every app.
fn hotkey<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    use meltty_input::{Key, KeyCombo, NamedKey};
    let s = String::deserialize(d)?;
    if s.trim().is_empty() {
        return Ok(String::new());
    }
    let combo: KeyCombo = s.parse().map_err(de::Error::custom)?;
    if combo.mods.is_empty() && !matches!(combo.key, Key::Named(NamedKey::F(_))) {
        return Err(de::Error::custom(format_args!(
            "`{s}` has no modifier; a global hotkey needs one (or a function key)"
        )));
    }
    Ok(s)
}

// ------------------------------------------------------------------ fonts

/// Smallest font size, in points (also the limit of font zoom).
pub const MIN_FONT_SIZE: f32 = 4.0;

/// Largest font size, in points (also the limit of font zoom).
pub const MAX_FONT_SIZE: f32 = 256.0;

// --------------------------------------------------------------- triggers

/// Most `[[triggers]]` entries.
pub const MAX_TRIGGERS: usize = 32;

/// Longest trigger regular expression, in bytes.
pub const MAX_TRIGGER_REGEX: usize = 1024;

/// Memory a compiled trigger regular expression may take, in bytes.
pub const TRIGGER_REGEX_SIZE_LIMIT: usize = 1 << 20;

/// `[[triggers]]`: a regular expression run on each line of output, and
/// what a match does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trigger {
    /// The regular expression (Rust `regex` syntax), matched against each
    /// line once it is complete.
    pub regex: String,
    /// What a match does.
    #[serde(default)]
    pub action: TriggerAction,
    /// The highlight colour; unset: the palette's yellow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Rgb>,
}

impl Trigger {
    /// Compile [`regex`](Trigger::regex) with the limits meltty uses.
    pub fn compile(&self) -> Result<regex::Regex, regex::Error> {
        compile_regex(&self.regex)
    }
}

/// Compile `pattern`, a regular expression from the config, with the
/// limits meltty puts on them ([`MAX_TRIGGER_REGEX`] bytes,
/// [`TRIGGER_REGEX_SIZE_LIMIT`] compiled).
pub fn compile_regex(pattern: &str) -> Result<regex::Regex, regex::Error> {
    if pattern.len() > MAX_TRIGGER_REGEX {
        return Err(regex::Error::Syntax(format!(
            "longer than {MAX_TRIGGER_REGEX} bytes"
        )));
    }
    regex::RegexBuilder::new(pattern)
        .size_limit(TRIGGER_REGEX_SIZE_LIMIT)
        .build()
}

/// `invalid regex "…": why`, the last line of the regex crate's error
/// (the others draw the pattern with a caret).
fn regex_error(pattern: &str, e: &regex::Error) -> String {
    let all = e.to_string();
    let why = all.lines().last().unwrap_or_default().trim();
    format!("invalid regex {pattern:?}: {why}")
}

/// What a trigger's match does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TriggerAction {
    /// Tint the background of the matched text.
    #[default]
    Highlight,
    /// Send a desktop notification with the line (`terminal.notifications`).
    Notify,
    /// Ring the bell (`terminal.bell`).
    Bell,
}

fn triggers<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Trigger>, D::Error> {
    let triggers = Vec::<Trigger>::deserialize(d)?;
    if triggers.len() > MAX_TRIGGERS {
        return Err(de::Error::custom(format_args!(
            "{} triggers, at most {MAX_TRIGGERS} are allowed",
            triggers.len()
        )));
    }
    for trigger in &triggers {
        if let Err(e) = trigger.compile() {
            return Err(de::Error::custom(regex_error(&trigger.regex, &e)));
        }
    }
    Ok(triggers)
}

/// Window title bar and border.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decorations {
    /// The system title bar and border.
    Full,
    /// A transparent title bar over full-size content: the terminal
    /// extends under it and the window controls float on top (macOS; same
    /// as `full` elsewhere).
    Transparent,
    /// No title bar and no border.
    None,
    /// One row at the top is the title bar and the tab bar: the window
    /// controls, the tabs (or the title) and a button that opens a tab.
    Unified,
}

impl Decorations {
    /// The name the configuration file uses.
    pub fn name(self) -> &'static str {
        match self {
            Decorations::Full => "full",
            Decorations::Transparent => "transparent",
            Decorations::None => "none",
            Decorations::Unified => "unified",
        }
    }
}

/// How new windows open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StartupMode {
    /// At `columns` × `lines`.
    #[default]
    Windowed,
    /// Maximized.
    Maximized,
    /// Fullscreen (a separate Space on macOS).
    Fullscreen,
}

// ---------------------------------------------------------------- tabs

/// `[tabs]`: the tab bar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabsConfig {
    /// When the tab bar is shown.
    pub visibility: TabBarVisibility,
    /// Where the tab bar is.
    pub position: TabBarPosition,
    /// Draw a progress bar on tabs (on panes while the tab bar is
    /// hidden) whose program reports progress (OSC 9;4).
    pub show_progress: bool,
    /// Show the key combo that goes to each of the first nine tabs
    /// (`goto_tab`) on the tab, dimmed, where there is room.
    pub show_shortcuts: bool,
}

impl TabsConfig {
    /// The defaults on `platform`: macOS tabs show their shortcut (⌘1 …)
    /// like iTerm2's, Linux tabs do not.
    pub fn default_for(platform: Platform) -> TabsConfig {
        TabsConfig {
            visibility: TabBarVisibility::Auto,
            position: TabBarPosition::Top,
            show_progress: true,
            show_shortcuts: platform == Platform::MacOs,
        }
    }
}

impl Default for TabsConfig {
    /// The defaults for [`Platform::current`].
    fn default() -> TabsConfig {
        TabsConfig::default_for(Platform::current())
    }
}

/// When the tab bar is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabBarVisibility {
    /// Only when the window has two or more tabs.
    #[default]
    Auto,
    /// Always.
    Always,
    /// Never (tabs still work from the keyboard).
    Never,
}

impl TabBarVisibility {
    /// Whether the bar is shown for a window with `tabs` tabs.
    pub fn is_visible(self, tabs: usize) -> bool {
        match self {
            TabBarVisibility::Auto => tabs >= 2,
            TabBarVisibility::Always => true,
            TabBarVisibility::Never => false,
        }
    }
}

/// Where the tab bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabBarPosition {
    /// Above the panes.
    #[default]
    Top,
    /// Below the panes.
    Bottom,
}

// ---------------------------------------------------------------- panes

/// `[panes]`: split panes. The divider colour is `colors.divider`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanesConfig {
    /// Width of the line between panes, logical px, 0 to 50. Dragging
    /// works on a slightly larger area.
    #[serde(deserialize_with = "divider_width")]
    pub divider_width: f32,
    /// How much to dim panes without focus, 0 (not at all) to 1 (black).
    #[serde(deserialize_with = "unit_interval")]
    pub dim_inactive: f32,
    /// Focus the pane under the mouse pointer without clicking.
    pub focus_follows_mouse: bool,
    /// Working directory of new panes and tabs.
    pub cwd: NewPaneCwd,
    /// What a pane is grabbed by to drag it somewhere else.
    pub handles: PaneHandles,
}

impl Default for PanesConfig {
    fn default() -> PanesConfig {
        PanesConfig {
            divider_width: 1.0,
            dim_inactive: 0.2,
            focus_follows_mouse: false,
            cwd: NewPaneCwd::Inherit,
            handles: PaneHandles::Corner,
        }
    }
}

/// What a pane is grabbed by to drag it somewhere else (besides
/// `mouse.move_pane_modifiers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneHandles {
    /// A small handle in the pane's top-right corner, shown while the
    /// pointer is there.
    #[default]
    Corner,
    /// A title bar on every pane of a tab with several, as Terminator
    /// has: the pane's title, a bell mark, a handle to drag.
    TitleBars,
    /// Nothing.
    None,
}

/// Working directory of new panes and tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NewPaneCwd {
    /// The focused pane's directory (from OSC 7, else its foreground
    /// process).
    #[default]
    Inherit,
    /// `terminal.working_directory`, or the home directory.
    Home,
}

// ---------------------------------------------------------------- colors

/// `[colors]`: all colours. Starts from the selected `theme`; every entry
/// here overrides the theme's value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Colors {
    /// Default text colour.
    pub foreground: Rgb,
    /// Default background colour.
    pub background: Rgb,
    /// Cursor colour.
    pub cursor: Rgb,
    /// Colour of the text under a block cursor.
    pub cursor_text: Rgb,
    /// Selected text colour; `None` keeps the text's own colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_foreground: Option<Rgb>,
    /// Selection background.
    pub selection_background: Rgb,
    /// ANSI colours 0–7.
    pub normal: AnsiColors,
    /// ANSI colours 8–15.
    pub bright: AnsiColors,
    /// Overrides for palette entries 16–255 (keys `"16"` to `"255"`).
    #[serde(
        serialize_with = "serialize_indexed",
        deserialize_with = "deserialize_indexed"
    )]
    pub indexed: BTreeMap<u8, Rgb>,
    /// Line between split panes.
    pub divider: Rgb,
    /// Tab bar.
    pub tab_bar: TabBarColors,
    /// Search matches.
    pub search: SearchColors,
    /// Tab progress bars.
    pub progress: ProgressColors,
    /// Pane title bars and handles.
    pub pane_title: PaneTitleColors,
    /// Text colours are raised to at least this WCAG contrast ratio
    /// against their background, 1.0 (off) to 21.0.
    #[serde(deserialize_with = "contrast_ratio")]
    pub minimum_contrast: f32,
}

impl Colors {
    /// The full 256-colour palette: ANSI 0–15 from `normal`/`bright`, the
    /// xterm 6×6×6 cube (16–231) and grey ramp (232–255), then `indexed`
    /// overrides.
    pub fn palette(&self) -> [Rgb; 256] {
        let mut palette = [Rgb::default(); 256];
        palette[..8].copy_from_slice(&self.normal.to_array());
        palette[8..16].copy_from_slice(&self.bright.to_array());
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        for (i, slot) in palette[16..232].iter_mut().enumerate() {
            *slot = Rgb::new(LEVELS[i / 36], LEVELS[(i / 6) % 6], LEVELS[i % 6]);
        }
        for (i, slot) in palette[232..].iter_mut().enumerate() {
            let v = 8 + 10 * i as u8;
            *slot = Rgb::new(v, v, v);
        }
        for (&i, &c) in &self.indexed {
            palette[usize::from(i)] = c;
        }
        palette
    }
}

impl Default for Colors {
    /// The default theme's colours.
    fn default() -> Colors {
        // Invariant: the default theme is built in (tested in `theme`).
        theme::builtin_theme(theme::DEFAULT_DARK_THEME).expect("default theme exists")
    }
}

/// The eight colours of one ANSI intensity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AnsiColors {
    /// Black (0 / 8).
    pub black: Rgb,
    /// Red (1 / 9).
    pub red: Rgb,
    /// Green (2 / 10).
    pub green: Rgb,
    /// Yellow (3 / 11).
    pub yellow: Rgb,
    /// Blue (4 / 12).
    pub blue: Rgb,
    /// Magenta (5 / 13).
    pub magenta: Rgb,
    /// Cyan (6 / 14).
    pub cyan: Rgb,
    /// White (7 / 15).
    pub white: Rgb,
}

impl AnsiColors {
    /// From colours in ANSI order (black, red, …, white).
    pub fn from_array(c: [Rgb; 8]) -> AnsiColors {
        AnsiColors {
            black: c[0],
            red: c[1],
            green: c[2],
            yellow: c[3],
            blue: c[4],
            magenta: c[5],
            cyan: c[6],
            white: c[7],
        }
    }

    /// The colours in ANSI order.
    pub fn to_array(&self) -> [Rgb; 8] {
        [
            self.black,
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
            self.white,
        ]
    }
}

/// `[colors.tab_bar]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabBarColors {
    /// Bar background and inactive tabs.
    pub background: Rgb,
    /// Inactive tab titles.
    pub foreground: Rgb,
    /// The active tab.
    pub active_background: Rgb,
    /// The active tab's title.
    pub active_foreground: Rgb,
}

/// `[colors.search]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SearchColors {
    /// Text of other matches.
    pub match_foreground: Rgb,
    /// Background of other matches.
    pub match_background: Rgb,
    /// Text of the current match.
    pub current_foreground: Rgb,
    /// Background of the current match.
    pub current_background: Rgb,
}

/// `[colors.progress]`: tab progress bars by OSC 9;4 state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProgressColors {
    /// Normal and indeterminate progress.
    pub normal: Rgb,
    /// Error state.
    pub error: Rgb,
    /// Paused / warning state.
    pub paused: Rgb,
}

/// `[colors.pane_title]`: pane title bars and handles, by Terminator's
/// meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PaneTitleColors {
    /// The focused pane's title (Terminator's "transmit").
    pub active_foreground: Rgb,
    /// The focused pane's bar.
    pub active_background: Rgb,
    /// The titles of panes that get broadcast input.
    pub receiving_foreground: Rgb,
    /// The bars of panes that get broadcast input.
    pub receiving_background: Rgb,
    /// The titles of the other panes.
    pub inactive_foreground: Rgb,
    /// The bars of the other panes.
    pub inactive_background: Rgb,
}

// ---------------------------------------------------------------- cursor

/// `[cursor]`: the text cursor. Programs can change style and blinking
/// (DECSCUSR); these are the defaults they reset to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CursorConfig {
    /// Shape.
    pub style: CursorStyle,
    /// Blink.
    pub blink: bool,
    /// Blink half-period in milliseconds, 100 to 5000.
    #[serde(deserialize_with = "blink_interval")]
    pub blink_interval_ms: u32,
    /// How the cursor looks in a pane or window without focus.
    pub unfocused: UnfocusedCursor,
}

impl Default for CursorConfig {
    fn default() -> CursorConfig {
        CursorConfig {
            style: CursorStyle::Block,
            blink: false,
            blink_interval_ms: 500,
            unfocused: UnfocusedCursor::Hollow,
        }
    }
}

/// Cursor shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CursorStyle {
    /// A filled cell.
    #[default]
    Block,
    /// A vertical bar at the left of the cell.
    Bar,
    /// A line under the cell.
    Underline,
}

/// Cursor without focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnfocusedCursor {
    /// An outlined block.
    #[default]
    Hollow,
    /// The same as with focus (but never blinking).
    Unchanged,
    /// Not drawn.
    Hidden,
}

// ---------------------------------------------------------------- terminal

/// `[terminal]`: the shell and terminal emulation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerminalConfig {
    /// Program to run; `None` runs the user's login shell (`$SHELL`, else
    /// the passwd entry) as a login shell. A leading `~/` is expanded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Arguments for `shell` (ignored when `shell` is `None`).
    pub shell_args: Vec<String>,
    /// Value of `TERM`.
    #[serde(deserialize_with = "term_name")]
    pub term: String,
    /// Extra environment variables for the shell.
    #[serde(deserialize_with = "deserialize_env")]
    pub env: BTreeMap<String, String>,
    /// Load meltty's shell integration into zsh, bash and fish started as
    /// the shell (prompt marks, exit status, working directory), and keep
    /// `icat` on `PATH` in them and sh.
    pub shell_integration: bool,
    /// Mark prompts (OSC 133) in the left padding, red after a failed
    /// command.
    pub prompt_marks: bool,
    /// Directory the first shell starts in; `None` is the home directory.
    /// A leading `~/` is expanded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<PathBuf>,
    /// Lines of scrollback per pane, 0 to 1 000 000.
    #[serde(deserialize_with = "scrollback_lines")]
    pub scrollback_lines: usize,
    /// The program `open_scrollback` shows the scrollback in, with its
    /// arguments: `{file}` in one is the file the scrollback is written
    /// to, else the file goes after the last.
    #[serde(deserialize_with = "scrollback_pager")]
    pub scrollback_pager: Vec<String>,
    /// Treat grapheme clusters (emoji sequences, combining marks) as one
    /// character for width and cursor movement.
    pub grapheme_clustering: bool,
    /// What programs may do with the clipboard via OSC 52.
    pub osc52: Osc52,
    /// When to ask before pasting: `"always"` before any text with a
    /// line break and before control characters into a program that did
    /// not turn on bracketed paste, `"auto"` only before text with a line
    /// break or control characters into such a program, `"never"`.
    /// `true` and `false` (older files) are `"always"` and `"never"`.
    pub confirm_paste: ConfirmPaste,
    /// What the bell (BEL) does.
    pub bell: Bell,
    /// Show desktop notifications requested by programs (OSC 9, 99, 777).
    pub notifications: bool,
    /// Notify when a command that ran at least this long (milliseconds, up
    /// to a day) finishes in a pane without focus (OSC 133 marks); 0 is
    /// off.
    #[serde(deserialize_with = "command_notify_ms")]
    pub notify_command_after_ms: u64,
    /// How long a pane watched for silence (`watch_silence`) must print
    /// nothing after it printed before it notifies, in seconds, 1 to a
    /// day.
    #[serde(deserialize_with = "silence_seconds")]
    pub silence_seconds: u32,
    /// Memory for images (kitty graphics, iTerm2 images, sixel) per pane,
    /// in MB, 0 to 65 536. Least recently used images not on screen are
    /// evicted first. 0 disables images.
    #[serde(deserialize_with = "image_memory")]
    pub image_memory_limit_mb: u32,
    /// How `toggle_timestamps` writes the time of each line, as for
    /// `strftime`; `None` is `%H:%M:%S`, with the date for lines written
    /// on another day.
    #[serde(
        skip_serializing_if = "Option::is_none",
        default,
        deserialize_with = "timestamps_format"
    )]
    pub timestamps_format: Option<String>,
}

impl Default for TerminalConfig {
    fn default() -> TerminalConfig {
        TerminalConfig {
            shell: None,
            shell_args: Vec::new(),
            term: "xterm-256color".to_owned(),
            env: BTreeMap::new(),
            shell_integration: true,
            prompt_marks: true,
            working_directory: None,
            scrollback_lines: 10_000,
            scrollback_pager: DEFAULT_SCROLLBACK_PAGER
                .iter()
                .map(|&a| a.to_owned())
                .collect(),
            grapheme_clustering: true,
            osc52: Osc52::Copy,
            confirm_paste: ConfirmPaste::Always,
            bell: Bell::Visual,
            notifications: true,
            notify_command_after_ms: 0,
            silence_seconds: 30,
            image_memory_limit_mb: 320,
            timestamps_format: None,
        }
    }
}

/// OSC 52 clipboard access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Osc52 {
    /// Programs may set the clipboard but not read it.
    #[default]
    Copy,
    /// Programs may set and read the clipboard.
    CopyPaste,
    /// OSC 52 is ignored.
    None,
}

impl Osc52 {
    /// Whether programs may write the clipboard.
    pub fn allows_copy(self) -> bool {
        matches!(self, Osc52::Copy | Osc52::CopyPaste)
    }

    /// Whether programs may read the clipboard.
    pub fn allows_paste(self) -> bool {
        matches!(self, Osc52::CopyPaste)
    }
}

/// When to ask before pasting (`terminal.confirm_paste`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfirmPaste {
    /// Before any text with a line break, even into a program that turned
    /// on bracketed paste (as iTerm2 does), and before control characters
    /// into one that did not.
    #[default]
    Always,
    /// Only before text that would run commands or act as keys: a line
    /// break or control characters, into a program that did not turn on
    /// bracketed paste (with it, control characters are removed and the
    /// program decides what a line break does).
    Auto,
    /// Never.
    Never,
}

impl ConfirmPaste {
    /// The values as written in the file.
    pub const NAMES: [&'static str; 3] = ["always", "auto", "never"];

    /// What makes pasting `text` worth a question, into a program that
    /// turned bracketed paste on (`bracketed`) or not; `None` pastes
    /// without asking.
    pub fn danger(self, text: &str, bracketed: bool) -> Option<PasteDanger> {
        match self {
            ConfirmPaste::Never => None,
            ConfirmPaste::Auto => paste_danger(text, bracketed),
            ConfirmPaste::Always => paste_danger(text, bracketed)
                .or_else(|| text.contains(['\n', '\r']).then_some(PasteDanger::Newline)),
        }
    }
}

impl<'de> Deserialize<'de> for ConfirmPaste {
    /// `"always"`, `"auto"` or `"never"`; `true` and `false` as files
    /// before these values had them (asking, as the default does, or
    /// not).
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<ConfirmPaste, D::Error> {
        struct ConfirmVisitor;

        impl Visitor<'_> for ConfirmVisitor {
            type Value = ConfirmPaste;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("\"always\", \"auto\" or \"never\" (or true or false)")
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<ConfirmPaste, E> {
                Ok(if v {
                    ConfirmPaste::Always
                } else {
                    ConfirmPaste::Never
                })
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<ConfirmPaste, E> {
                match v {
                    "auto" => Ok(ConfirmPaste::Auto),
                    "always" => Ok(ConfirmPaste::Always),
                    "never" => Ok(ConfirmPaste::Never),
                    other => Err(E::unknown_variant(other, &ConfirmPaste::NAMES)),
                }
            }
        }

        d.deserialize_any(ConfirmVisitor)
    }
}

/// What the bell does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Bell {
    /// Flash the pane briefly (and mark the tab if it is not active).
    #[default]
    Visual,
    /// Play the system alert sound.
    Audible,
    /// Nothing.
    None,
}

// ---------------------------------------------------------------- mouse

/// `[mouse]`: mouse, selection and links.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MouseConfig {
    /// Hide the pointer while typing; it reappears when moved.
    pub hide_while_typing: bool,
    /// Copy selected text to the clipboard as soon as it is selected. (On
    /// Linux the primary selection is always set.)
    pub copy_on_select: bool,
    /// Modifiers to hold while clicking a URL to open it (`"none"` opens
    /// on a plain click).
    #[serde(
        serialize_with = "serialize_modifiers",
        deserialize_with = "deserialize_modifiers"
    )]
    pub url_modifier: Modifiers,
    /// Modifiers to hold while dragging anywhere in a pane to move it to
    /// another place, tab or window (`"none"` turns that off).
    #[serde(
        serialize_with = "serialize_modifiers",
        deserialize_with = "deserialize_modifiers"
    )]
    pub move_pane_modifiers: Modifiers,
    /// Characters that end a word for double-click selection, besides
    /// whitespace.
    pub word_separators: String,
    /// Multiplier for wheel and trackpad scrolling, 0.01 to 100.
    #[serde(deserialize_with = "scroll_multiplier")]
    pub scroll_multiplier: f32,
}

impl MouseConfig {
    /// The defaults for `platform`: Command-click and copy-on-select on
    /// macOS (iTerm2), Control-click and no copy-on-select on Linux; panes
    /// move with Command-Option-Shift-drag on macOS, Ctrl-Alt-Shift-drag on
    /// Linux (where Alt- and Super-drag move windows).
    pub fn default_for(platform: Platform) -> MouseConfig {
        let (url_modifier, copy_on_select, move_pane) = match platform {
            Platform::MacOs => (Modifiers::SUPER, true, Modifiers::SUPER),
            Platform::Linux => (Modifiers::CTRL, false, Modifiers::CTRL),
        };
        MouseConfig {
            hide_while_typing: true,
            copy_on_select,
            url_modifier,
            move_pane_modifiers: move_pane | Modifiers::ALT | Modifiers::SHIFT,
            word_separators: ",│`|:\"'()[]{}<>".to_owned(),
            scroll_multiplier: 1.0,
        }
    }
}

impl Default for MouseConfig {
    fn default() -> MouseConfig {
        MouseConfig::default_for(Platform::current())
    }
}

// ---------------------------------------------------------------- find

/// `[find]`: searching.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FindConfig {
    /// Copy the match chosen in a search to the clipboard (and the paste
    /// history): the one Enter takes or goes to in the search bar, as Tab
    /// grows it, the one Enter goes to in find in all panes. Never as the
    /// query is typed, never on Escape.
    pub copy_on_find: bool,
}

impl Default for FindConfig {
    fn default() -> FindConfig {
        FindConfig { copy_on_find: true }
    }
}

// --------------------------------------------------------------- links

/// `[links]`: opening files and links.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinksConfig {
    /// The editor that opens a file at a line (a click on `path:line`
    /// with the link modifier, Open in Editor): the program and its
    /// arguments, `{file}`, `{line}` and `{column}` in them filled in.
    /// Empty: `$VISUAL`, `$EDITOR`, else one found on the machine.
    #[serde(deserialize_with = "editor_argv")]
    pub editor: Vec<String>,
}

fn editor_argv<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let argv = Vec::<String>::deserialize(d)?;
    if argv.is_empty() {
        return Ok(argv);
    }
    check_argv(argv)
}

// ---------------------------------------------------------- context menu

/// The default `context_menu.search_url`.
pub const DEFAULT_SEARCH_URL: &str = "https://www.google.com/search?q={query}";

/// Longest `context_menu.search_url`, in bytes.
pub const MAX_SEARCH_URL: usize = 2048;

/// Most `[[context_menu.actions]]`.
pub const MAX_CONTEXT_ACTIONS: usize = 32;

/// Longest title of a context menu action, in characters.
pub const MAX_CONTEXT_ACTION_TITLE: usize = 80;

/// Most arguments of a context menu action's `run`, the program
/// included.
pub const MAX_CONTEXT_ACTION_ARGS: usize = 64;

/// Longest argument of a context menu action's `run`, in bytes (before
/// the placeholders are filled in).
pub const MAX_CONTEXT_ACTION_ARG: usize = 4096;

/// The placeholders a context menu action's `run` may hold, each
/// replaced inside its argument by what was clicked.
pub const CONTEXT_PLACEHOLDERS: &[&str] = &[
    "url",
    "path",
    "line",
    "column",
    "hash",
    "selection",
    "cwd",
    "command",
];

/// `[context_menu]`: what the menu on a right click offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextMenuConfig {
    /// The web search for the selection: an `http` or `https` URL with
    /// `{query}` where the search goes.
    #[serde(deserialize_with = "search_url")]
    pub search_url: String,
    /// Items of the user's own: a program to run on what was clicked.
    #[serde(deserialize_with = "context_actions")]
    pub actions: Vec<ContextAction>,
}

impl Default for ContextMenuConfig {
    fn default() -> ContextMenuConfig {
        ContextMenuConfig {
            search_url: DEFAULT_SEARCH_URL.to_owned(),
            actions: Vec::new(),
        }
    }
}

/// `[[context_menu.actions]]`: an item of the context menu that runs a
/// program, never through a shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextAction {
    /// The item's title.
    pub title: String,
    /// What it is offered on.
    pub on: ContextOn,
    /// The program and its arguments; a placeholder (`{path}`) in an
    /// argument is replaced by its value, the argument staying one.
    pub run: Vec<String>,
    /// Where the program runs.
    #[serde(rename = "in", default)]
    pub run_in: RunIn,
}

/// What a context menu action is offered on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContextOn {
    /// A link (an OSC 8 hyperlink or a URL in the text).
    Link,
    /// A file or directory that exists.
    Path,
    /// A file that exists.
    File,
    /// A directory that exists.
    Directory,
    /// A git commit hash, in a git work tree.
    Hash,
    /// The selection.
    Selection,
    /// A command block (shell integration).
    Command,
    /// Everywhere.
    Always,
}

/// Where a context menu action's program runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunIn {
    /// Without a terminal; its output is dropped.
    #[default]
    Background,
    /// In a new split of the pane (it closes when the program ends).
    Split,
    /// In a new tab.
    Tab,
}

fn context_actions<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ContextAction>, D::Error> {
    let actions = Vec::<ContextAction>::deserialize(d)?;
    if actions.len() > MAX_CONTEXT_ACTIONS {
        return Err(de::Error::custom(format_args!(
            "{} actions, at most {MAX_CONTEXT_ACTIONS} are allowed",
            actions.len()
        )));
    }
    for action in &actions {
        action.check().map_err(de::Error::custom)?;
    }
    Ok(actions)
}

impl ContextAction {
    /// Why the action cannot be offered, if it cannot.
    pub fn check(&self) -> Result<(), String> {
        let title = self.title.trim();
        if title.is_empty() || title.chars().any(char::is_control) {
            return Err("an action needs a `title` of one line".to_owned());
        }
        if title.chars().count() > MAX_CONTEXT_ACTION_TITLE {
            return Err(format!(
                "title {title:?} is longer than {MAX_CONTEXT_ACTION_TITLE} characters"
            ));
        }
        let Some(program) = self.run.first() else {
            return Err(format!("{title:?}: `run` needs the program to run"));
        };
        if program.trim().is_empty() {
            return Err(format!("{title:?}: `run` starts with an empty program"));
        }
        if self.run.len() > MAX_CONTEXT_ACTION_ARGS {
            return Err(format!(
                "{title:?}: `run` has {} arguments, at most {MAX_CONTEXT_ACTION_ARGS} are allowed",
                self.run.len()
            ));
        }
        for arg in &self.run {
            if arg.len() > MAX_CONTEXT_ACTION_ARG || arg.contains('\0') {
                return Err(format!(
                    "{title:?}: an argument is longer than {MAX_CONTEXT_ACTION_ARG} bytes or holds a NUL"
                ));
            }
            if let Some(unknown) = placeholders(arg).find(|p| !CONTEXT_PLACEHOLDERS.contains(p)) {
                return Err(format!(
                    "{title:?}: unknown placeholder {{{unknown}}} (known: {})",
                    CONTEXT_PLACEHOLDERS
                        .iter()
                        .map(|p| format!("{{{p}}}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
            }
        }
        Ok(())
    }
}

/// The placeholders in `arg`: the names in `{name}` where the name is a
/// word of lowercase letters (so `{}` and `{ a }` stay text).
pub fn placeholders(arg: &str) -> impl Iterator<Item = &str> {
    arg.split('{').skip(1).filter_map(|rest| {
        let (name, _) = rest.split_once('}')?;
        (!name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase())).then_some(name)
    })
}

fn search_url<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let lower = s.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(de::Error::custom("must start with https:// or http://"));
    }
    if !s.contains("{query}") {
        return Err(de::Error::custom("needs {query} where the search goes"));
    }
    if s.len() > MAX_SEARCH_URL || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(de::Error::custom(format_args!(
            "must be one URL of at most {MAX_SEARCH_URL} bytes, without spaces"
        )));
    }
    Ok(s)
}

// ---------------------------------------------------------- quick select

/// The default `quick_select.alphabet`: the home row first.
pub const DEFAULT_QUICK_SELECT_ALPHABET: &str = "asdfghjklqwertyuiopzxcvbnm";

/// Most `quick_select.patterns`.
pub const MAX_QUICK_SELECT_PATTERNS: usize = 32;

/// `[quick_select]`: picking text on the screen by the hint drawn over
/// it (`quick_select`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickSelectConfig {
    /// The letters of the hints, the first ones for the matches nearest
    /// the cursor: 2 to 26 different lowercase ASCII letters.
    #[serde(deserialize_with = "quick_select_alphabet")]
    pub alphabet: String,
    /// More things to pick, as regular expressions (Rust `regex`
    /// syntax); with a capture group, its first group is what is picked.
    #[serde(deserialize_with = "quick_select_patterns")]
    pub patterns: Vec<String>,
}

impl Default for QuickSelectConfig {
    fn default() -> QuickSelectConfig {
        QuickSelectConfig {
            alphabet: DEFAULT_QUICK_SELECT_ALPHABET.to_owned(),
            patterns: Vec::new(),
        }
    }
}

impl QuickSelectConfig {
    /// The compiled [`patterns`](QuickSelectConfig::patterns); the loader
    /// already turned away the ones that do not compile.
    pub fn compile_patterns(&self) -> Vec<regex::Regex> {
        self.patterns
            .iter()
            .filter_map(|p| compile_regex(p).ok())
            .collect()
    }
}

fn quick_select_alphabet<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let letters = s.chars().all(|c| c.is_ascii_lowercase());
    let unique = s
        .bytes()
        .enumerate()
        .all(|(i, b)| !s.as_bytes()[..i].contains(&b));
    if !letters || !unique || !(2..=26).contains(&s.len()) {
        return Err(de::Error::custom(
            "needs 2 to 26 different lowercase letters a to z",
        ));
    }
    Ok(s)
}

fn quick_select_patterns<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let patterns = Vec::<String>::deserialize(d)?;
    if patterns.len() > MAX_QUICK_SELECT_PATTERNS {
        return Err(de::Error::custom(format_args!(
            "{} patterns, at most {MAX_QUICK_SELECT_PATTERNS} are allowed",
            patterns.len()
        )));
    }
    for pattern in &patterns {
        if let Err(e) = compile_regex(pattern) {
            return Err(de::Error::custom(regex_error(pattern, &e)));
        }
    }
    Ok(patterns)
}

// ---------------------------------------------------------------- macos

/// `[macos]`: options that only apply on macOS.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MacosConfig {
    /// Which Option keys act as Alt (sending ESC-prefixed keys) instead of
    /// typing special characters.
    pub option_as_alt: OptionAsAlt,
}

/// Which Option keys act as Alt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OptionAsAlt {
    /// Neither: Option types characters (needed by layouts such as Polish
    /// Pro). The arrow/backspace text navigation bindings still work.
    #[default]
    None,
    /// Only the left Option key.
    Left,
    /// Only the right Option key.
    Right,
    /// Both Option keys.
    Both,
}

impl OptionAsAlt {
    /// Whether the left Option key acts as Alt.
    pub fn left(self) -> bool {
        matches!(self, OptionAsAlt::Left | OptionAsAlt::Both)
    }

    /// Whether the right Option key acts as Alt.
    pub fn right(self) -> bool {
        matches!(self, OptionAsAlt::Right | OptionAsAlt::Both)
    }
}

// ---------------------------------------------------------------- serde helpers

/// A float in `min..=max` (integers accepted).
fn float_in<'de, D: Deserializer<'de>>(d: D, min: f64, max: f64) -> Result<f32, D::Error> {
    let v = f64::deserialize(d)?;
    if (min..=max).contains(&v) {
        Ok(v as f32)
    } else {
        Err(de::Error::custom(format_args!(
            "{v} is out of range, expected {min} to {max}"
        )))
    }
}

/// An integer in `min..=max`.
fn int_in<'de, D: Deserializer<'de>, T: TryFrom<i64>>(
    d: D,
    min: i64,
    max: i64,
) -> Result<T, D::Error> {
    let v = i64::deserialize(d)?;
    match T::try_from(v) {
        Ok(t) if (min..=max).contains(&v) => Ok(t),
        _ => Err(de::Error::custom(format_args!(
            "{v} is out of range, expected {min} to {max}"
        ))),
    }
}

macro_rules! ranged {
    ($( $name:ident: $ty:ty = $f:ident($min:expr, $max:expr); )*) => {
        $(
            fn $name<'de, D: Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
                $f(d, $min, $max)
            }
        )*
    };
}

ranged! {
    font_size: f32 = float_in(MIN_FONT_SIZE.into(), MAX_FONT_SIZE.into());
    cell_factor: f32 = float_in(0.5, 3.0);
    unit_interval: f32 = float_in(0.0, 1.0);
    divider_width: f32 = float_in(0.0, 50.0);
    contrast_ratio: f32 = float_in(1.0, 21.0);
    scroll_multiplier: f32 = float_in(0.01, 100.0);
    window_columns: u16 = int_in(10, 1000);
    window_lines: u16 = int_in(2, 1000);
    blink_interval: u32 = int_in(100, 5000);
    scrollback_lines: usize = int_in(0, 1_000_000);
    image_memory: u32 = int_in(0, 65_536);
    command_notify_ms: u64 = int_in(0, 86_400_000);
    silence_seconds: u32 = int_in(1, 86_400);
    undo_close_seconds: u32 = int_in(0, 3600);
}

fn nonempty_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.trim().is_empty() {
        Err(de::Error::custom("must not be empty"))
    } else {
        Ok(s)
    }
}

/// Longest `terminal.timestamps_format`, in bytes.
pub const MAX_TIMESTAMPS_FORMAT: usize = 32;

fn timestamps_format<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    if s.trim().is_empty() || s.len() > MAX_TIMESTAMPS_FORMAT || s.chars().any(char::is_control) {
        Err(de::Error::custom(format_args!(
            "invalid timestamps format {s:?}, expected a strftime format of at most \
             {MAX_TIMESTAMPS_FORMAT} bytes such as \"%H:%M:%S\""
        )))
    } else {
        Ok(Some(s))
    }
}

/// The default `terminal.scrollback_pager`: less, showing colours,
/// at the end.
pub const DEFAULT_SCROLLBACK_PAGER: &[&str] = &["less", "-R", "+G"];

/// Most arguments of `terminal.scrollback_pager`, the program included.
pub const MAX_PAGER_ARGS: usize = 64;

/// Longest argument of `terminal.scrollback_pager`, in bytes.
pub const MAX_PAGER_ARG: usize = 4096;

fn scrollback_pager<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    check_argv(Vec::<String>::deserialize(d)?)
}

/// `argv` if it names a program and is of a sane size.
fn check_argv<E: de::Error>(argv: Vec<String>) -> Result<Vec<String>, E> {
    let Some(program) = argv.first() else {
        return Err(E::custom("needs the program to run"));
    };
    if program.trim().is_empty() {
        return Err(E::custom("starts with an empty program"));
    }
    if argv.len() > MAX_PAGER_ARGS {
        return Err(E::custom(format_args!(
            "{} arguments, at most {MAX_PAGER_ARGS} are allowed",
            argv.len()
        )));
    }
    if argv
        .iter()
        .any(|a| a.len() > MAX_PAGER_ARG || a.contains('\0'))
    {
        return Err(E::custom(format_args!(
            "an argument is longer than {MAX_PAGER_ARG} bytes or holds a NUL"
        )));
    }
    Ok(argv)
}

fn term_name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Err(de::Error::custom(format_args!(
            "invalid TERM value {s:?}, expected a terminfo name such as \"xterm-256color\""
        )))
    } else {
        Ok(s)
    }
}

/// Deserialize a map whose keys are validated one by one.
///
/// The key check runs while deserializing the *value*, so an error is
/// attributed to the path of that entry (`colors.indexed.300`) and the
/// loader can drop just that entry instead of the whole map.
fn checked_map<'de, D, K, V>(
    d: D,
    check_key: fn(&str) -> Result<K, String>,
    check_value: fn(V) -> Result<V, String>,
) -> Result<BTreeMap<K, V>, D::Error>
where
    D: Deserializer<'de>,
    K: Ord,
    V: Deserialize<'de>,
{
    struct Entry<K, V> {
        key: Result<K, String>,
        check_value: fn(V) -> Result<V, String>,
    }

    impl<'de, K, V: Deserialize<'de>> DeserializeSeed<'de> for Entry<K, V> {
        type Value = (K, V);

        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(K, V), D::Error> {
            let key = self.key.map_err(de::Error::custom)?;
            let value = (self.check_value)(V::deserialize(d)?).map_err(de::Error::custom)?;
            Ok((key, value))
        }
    }

    struct MapVisitor<K, V> {
        check_key: fn(&str) -> Result<K, String>,
        check_value: fn(V) -> Result<V, String>,
        marker: PhantomData<fn() -> (K, V)>,
    }

    impl<'de, K: Ord, V: Deserialize<'de>> Visitor<'de> for MapVisitor<K, V> {
        type Value = BTreeMap<K, V>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a table")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<BTreeMap<K, V>, A::Error> {
            let mut out = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                let (k, v) = map.next_value_seed(Entry {
                    key: (self.check_key)(&key),
                    check_value: self.check_value,
                })?;
                out.insert(k, v);
            }
            Ok(out)
        }
    }

    d.deserialize_map(MapVisitor {
        check_key,
        check_value,
        marker: PhantomData,
    })
}

fn deserialize_indexed<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<u8, Rgb>, D::Error> {
    checked_map(
        d,
        |key| match key.trim().parse::<u8>() {
            Ok(i) if i >= 16 => Ok(i),
            _ => Err(format!(
                "invalid palette index `{key}`, expected 16 to 255 (0-15 are set in \
                 [colors.normal] and [colors.bright])"
            )),
        },
        Ok,
    )
}

fn serialize_indexed<S: Serializer>(map: &BTreeMap<u8, Rgb>, s: S) -> Result<S::Ok, S::Error> {
    s.collect_map(map.iter().map(|(k, v)| (k.to_string(), v)))
}

fn deserialize_env<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    checked_map(
        d,
        |key| {
            if key.is_empty() || key.contains(['=', '\0']) {
                Err(format!(
                    "invalid environment variable name {key:?} (must be non-empty, without \
                     `=` or NUL)"
                ))
            } else {
                Ok(key.to_owned())
            }
        },
        |value: String| {
            if value.contains('\0') {
                Err("environment variable values cannot contain NUL".to_owned())
            } else {
                Ok(value)
            }
        },
    )
}

/// Parse modifiers written like a combo prefix: `"cmd"`, `"ctrl+shift"`,
/// `"none"`.
pub(crate) fn parse_modifiers(s: &str) -> Result<Modifiers, String> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("none") {
        return Ok(Modifiers::empty());
    }
    // Reuse the combo parser for modifier names by adding a dummy key.
    format!("{s}+a")
        .parse::<KeyCombo>()
        .map(|c| c.mods)
        .map_err(|_| {
            format!(
                "invalid modifiers `{s}`, expected names joined by `+` such as \"cmd\", \
                 \"ctrl+shift\" or \"none\""
            )
        })
}

/// Format modifiers as `parse_modifiers` reads them (`"super"` for the
/// Command/logo key, `"none"` when empty).
pub(crate) fn modifiers_to_string(mods: Modifiers, platform: Platform) -> String {
    if mods.bindable().is_empty() {
        return "none".to_owned();
    }
    let combo = crate::keybindings::format_combo(
        &KeyCombo::new(meltty_input::Key::Char('a'), mods),
        platform,
    );
    combo.trim_end_matches("+a").to_owned()
}

fn deserialize_modifiers<'de, D: Deserializer<'de>>(d: D) -> Result<Modifiers, D::Error> {
    let s = String::deserialize(d)?;
    parse_modifiers(&s).map_err(de::Error::custom)
}

fn serialize_modifiers<S: Serializer>(mods: &Modifiers, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&modifiers_to_string(*mods, Platform::Linux))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_defaults_differ_where_documented() {
        let mac = Config::default_for(Platform::MacOs);
        let linux = Config::default_for(Platform::Linux);
        assert_eq!(mac.font.family, "Menlo");
        assert_eq!(mac.font.size, 13.0);
        assert_eq!(linux.font.family, "monospace");
        assert_eq!(linux.font.size, 11.0);
        assert_eq!(mac.mouse.url_modifier, Modifiers::SUPER);
        assert_eq!(linux.mouse.url_modifier, Modifiers::CTRL);
        let drag = Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(mac.mouse.move_pane_modifiers, Modifiers::SUPER | drag);
        assert_eq!(linux.mouse.move_pane_modifiers, Modifiers::CTRL | drag);
        assert!(mac.mouse.copy_on_select);
        assert!(!linux.mouse.copy_on_select);
        assert!(mac.tabs.show_shortcuts);
        assert!(!linux.tabs.show_shortcuts);
        assert_eq!(mac.keybindings, Keybindings::defaults(Platform::MacOs));
        assert_eq!(linux.keybindings, Keybindings::defaults(Platform::Linux));
        // Everything else is shared.
        assert_eq!(mac.window, linux.window);
        let tabs = TabsConfig {
            show_shortcuts: false,
            ..mac.tabs.clone()
        };
        assert_eq!(tabs, linux.tabs);
        assert_eq!(mac.terminal, linux.terminal);
        assert_eq!(mac.colors, linux.colors);
    }

    #[test]
    fn defaults_match_the_spec() {
        let c = Config::default_for(Platform::Linux);
        assert_eq!(c.theme, ThemeSetting::default());
        assert_eq!(c.theme_colors, ThemeColors::default());
        assert_eq!(c.colors, c.theme_colors.dark);
        assert!(c.keybindings_inherit_defaults);
        assert!(c.font.ligatures);
        assert!(c.font.builtin_box_drawing);
        assert_eq!(c.terminal.term, "xterm-256color");
        assert_eq!(c.terminal.scrollback_lines, 10_000);
        assert_eq!(c.terminal.osc52, Osc52::Copy);
        assert_eq!(c.terminal.confirm_paste, ConfirmPaste::Always);
        assert_eq!(c.terminal.image_memory_limit_mb, 320);
        assert_eq!(c.terminal.shell, None);
        assert_eq!(c.tabs.visibility, TabBarVisibility::Auto);
        assert_eq!(c.window.decorations, Decorations::Unified);
        assert_eq!(c.cursor.unfocused, UnfocusedCursor::Hollow);
        assert_eq!(c.macos.option_as_alt, OptionAsAlt::None);
        assert_eq!(c.panes.cwd, NewPaneCwd::Inherit);
    }

    #[test]
    fn tab_bar_visibility() {
        assert!(!TabBarVisibility::Auto.is_visible(1));
        assert!(TabBarVisibility::Auto.is_visible(2));
        assert!(TabBarVisibility::Always.is_visible(1));
        assert!(!TabBarVisibility::Never.is_visible(5));
    }

    #[test]
    fn confirm_paste_takes_its_names_and_the_old_bools() {
        let value = |v: &str| {
            let loaded = crate::parse(&format!("[terminal]\nconfirm_paste = {v}\n")).unwrap();
            (loaded.config.terminal.confirm_paste, loaded.diagnostics)
        };
        for (v, want) in [
            ("\"auto\"", ConfirmPaste::Auto),
            ("\"always\"", ConfirmPaste::Always),
            ("\"never\"", ConfirmPaste::Never),
            ("true", ConfirmPaste::Always),
            ("false", ConfirmPaste::Never),
        ] {
            let (got, diagnostics) = value(v);
            assert_eq!(got, want, "{v}");
            assert!(diagnostics.is_empty(), "{v}: {diagnostics:?}");
        }
        for bad in ["\"sometimes\"", "1", "\"Auto\""] {
            let (got, diagnostics) = value(bad);
            assert_eq!(got, ConfirmPaste::Always, "{bad}: the default");
            assert_eq!(diagnostics.len(), 1, "{bad}");
        }
        let (_, diagnostics) = value("\"sometimes\"");
        assert!(
            diagnostics[0].message.contains("always"),
            "{}",
            diagnostics[0].message
        );
        // Written back as a name.
        let mut config = Config::default_for(Platform::Linux);
        config.terminal.confirm_paste = ConfirmPaste::Auto;
        let text = toml::to_string(&config.terminal).unwrap();
        assert!(text.contains("confirm_paste = \"auto\""), "{text}");
    }

    #[test]
    fn confirm_paste_asks_before_line_breaks_and_control_characters() {
        use ConfirmPaste::*;
        let nl = Some(PasteDanger::Newline);
        let ctl = Some(PasteDanger::ControlCharacter);
        // Text, bracketed paste on, and what auto, always, never ask.
        for (text, bracketed, auto, always) in [
            ("ls", false, None, None),
            ("ls\n", false, nl, nl),
            ("ls\n", true, None, nl),
            ("ls\r", true, None, nl),
            ("a\x1b[31m", false, ctl, ctl),
            // Bracketed paste removes control characters.
            ("a\x1b[31m", true, None, None),
            ("a\x03\nb", true, None, nl),
            ("tab\there", false, None, None),
        ] {
            assert_eq!(Auto.danger(text, bracketed), auto, "auto {text:?}");
            assert_eq!(Always.danger(text, bracketed), always, "always {text:?}");
            assert_eq!(Never.danger(text, bracketed), None, "never {text:?}");
        }
    }

    #[test]
    fn osc52_and_option_as_alt_helpers() {
        assert!(Osc52::Copy.allows_copy() && !Osc52::Copy.allows_paste());
        assert!(Osc52::CopyPaste.allows_paste());
        assert!(!Osc52::None.allows_copy());
        assert!(OptionAsAlt::Both.left() && OptionAsAlt::Both.right());
        assert!(OptionAsAlt::Left.left() && !OptionAsAlt::Left.right());
        assert!(!OptionAsAlt::None.left());
    }

    #[test]
    fn palette_follows_xterm() {
        let mut colors = Colors::default();
        let p = colors.palette();
        assert_eq!(p[1], colors.normal.red);
        assert_eq!(p[15], colors.bright.white);
        assert_eq!(p[16], Rgb::new(0, 0, 0));
        assert_eq!(p[21], Rgb::new(0, 0, 255));
        assert_eq!(p[196], Rgb::new(255, 0, 0));
        assert_eq!(p[231], Rgb::new(255, 255, 255));
        assert_eq!(p[232], Rgb::new(8, 8, 8));
        assert_eq!(p[255], Rgb::new(238, 238, 238));
        colors.indexed.insert(100, Rgb::new(1, 2, 3));
        assert_eq!(colors.palette()[100], Rgb::new(1, 2, 3));
    }

    #[test]
    fn font_features_parse_and_display() {
        let f = |s: &str| s.parse::<FontFeature>();
        assert_eq!(
            f("+liga"),
            Ok(FontFeature {
                tag: *b"liga",
                value: 1
            })
        );
        assert_eq!(f("-calt").unwrap().value, 0);
        assert_eq!(f("ss01").unwrap().value, 1);
        assert_eq!(f("cv01=3").unwrap().value, 3);
        assert_eq!(f(" zero ").unwrap().tag_str(), "zero");
        for bad in [
            "",
            "+lig",
            "ligatures",
            "cv01=x",
            "cv01=70000",
            "+li\u{1}a",
            "+ąbc",
        ] {
            assert!(f(bad).is_err(), "{bad:?}");
        }
        for s in ["+liga", "-calt", "cv01=3"] {
            assert_eq!(f(s).unwrap().to_string(), s);
        }
    }

    #[test]
    fn modifiers_parse_and_format() {
        assert_eq!(parse_modifiers("cmd"), Ok(Modifiers::SUPER));
        assert_eq!(
            parse_modifiers("ctrl+shift"),
            Ok(Modifiers::CTRL | Modifiers::SHIFT)
        );
        assert_eq!(parse_modifiers("none"), Ok(Modifiers::empty()));
        assert_eq!(parse_modifiers(""), Ok(Modifiers::empty()));
        assert!(parse_modifiers("ctrl+x").is_err());
        assert!(parse_modifiers("hyperdrive").is_err());
        assert_eq!(
            modifiers_to_string(Modifiers::SUPER, Platform::MacOs),
            "cmd"
        );
        assert_eq!(
            modifiers_to_string(Modifiers::CTRL | Modifiers::SHIFT, Platform::Linux),
            "ctrl+shift"
        );
        assert_eq!(
            modifiers_to_string(Modifiers::empty(), Platform::Linux),
            "none"
        );
    }

    #[test]
    fn default_config_survives_a_toml_round_trip() {
        for platform in Platform::ALL {
            let mut config = Config::default_for(platform);
            config.colors.indexed.insert(42, Rgb::new(9, 9, 9));
            config.terminal.env.insert("FOO".into(), "bar".into());
            config.font.features.push("cv01=2".parse().unwrap());
            config.terminal.working_directory = Some("/tmp".into());
            let value = toml::Value::try_from(&config).unwrap();
            let mut back: Config = value.try_into().unwrap();
            back.keybindings = config.keybindings.clone();
            assert_eq!(back, config, "{platform}");
        }
    }

    #[test]
    fn ranges_are_enforced() {
        fn window(src: &str) -> Result<WindowConfig, String> {
            let mut value = toml::Value::try_from(WindowConfig::default()).unwrap();
            let patch: toml::Table = toml::from_str(src).unwrap();
            for (k, v) in patch {
                value.as_table_mut().unwrap().insert(k, v);
            }
            value
                .try_into()
                .map_err(|e: toml::de::Error| e.message().to_owned())
        }
        assert!(window("opacity = 0.5").is_ok());
        assert!(window("opacity = 1").is_ok());
        assert_eq!(
            window("opacity = 1.5"),
            Err("1.5 is out of range, expected 0 to 1".into())
        );
        assert!(window("opacity = nan").is_err());
        assert_eq!(
            window("columns = 5"),
            Err("5 is out of range, expected 10 to 1000".into())
        );
        assert!(window("columns = 70000").is_err());
        assert_eq!(
            window("padding = 8").unwrap().padding,
            Padding { x: 8.0, y: 8.0 }
        );
        assert_eq!(
            window("padding = { x = 1, y = 2.5 }").unwrap().padding,
            Padding { x: 1.0, y: 2.5 }
        );
        assert!(window("padding = -1").is_err());
        assert!(window("padding = { x = 1 }").is_err());
        assert_eq!(
            window("padding = { x = 1, y = 1, z = 1 }").unwrap().padding,
            Padding { x: 1.0, y: 1.0 }
        );
        assert!(window("decorations = \"fancy\"").is_err());
        assert_eq!(
            window("decorations = \"transparent\"").unwrap().decorations,
            Decorations::Transparent
        );
        assert_eq!(
            window("decorations = \"unified\"").unwrap().decorations,
            Decorations::Unified
        );
    }

    #[test]
    fn silence_takes_a_second_to_a_day() {
        let terminal = |src: &str| -> Result<TerminalConfig, String> {
            let mut value = toml::Value::try_from(TerminalConfig::default()).unwrap();
            let patch: toml::Table = toml::from_str(src).unwrap();
            for (k, v) in patch {
                value.as_table_mut().unwrap().insert(k, v);
            }
            value
                .try_into()
                .map_err(|e: toml::de::Error| e.message().to_owned())
        };
        assert_eq!(TerminalConfig::default().silence_seconds, 30);
        assert_eq!(terminal("silence_seconds = 1").unwrap().silence_seconds, 1);
        assert_eq!(
            terminal("silence_seconds = 86400").unwrap().silence_seconds,
            86_400
        );
        assert_eq!(
            terminal("silence_seconds = 0"),
            Err("0 is out of range, expected 1 to 86400".into())
        );
        assert!(terminal("silence_seconds = 86401").is_err());
        assert!(terminal("silence_seconds = 1.5").is_err());
    }
}
