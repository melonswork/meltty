//! Theme files: `theme = "/path/to/file"` (`~` and paths relative to the
//! config file work too), or a file in the `themes` directory next to the
//! config file, selected by its name without the extension
//! (`themes/Dracula Pro.itermcolors` is `theme = "Dracula Pro"`).
//!
//! Formats, told apart by extension or else by content:
//!
//! - meltty's own (`.toml`): the keys of `[colors]` at the top level (or
//!   in a `[colors]` table). `foreground`, `background` and the 16 ANSI
//!   colours are required; the rest is derived as for the built-in
//!   themes unless given.
//! - Alacritty's TOML (`[colors.primary]`, `[colors.normal]` …).
//! - iTerm2's `.itermcolors` (an XML property list).
//! - kitty's theme files (`color0 #282a36`, usually `.conf`) and Ghostty's
//!   (`palette = 0=#282a36`, `background = 282a36`, no extension).
//!
//! Files are capped at [`MAX_THEME_FILE_SIZE`]; a bad file is an error
//! that names the problem, never a panic.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::Deserialize as _;
use toml::{Table, Value};

use super::{Appearance, DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, Palette, same_name};
use crate::color::Rgb;
use crate::path::{expand_tilde, home_dir};
use crate::schema::Colors;

/// Theme files larger than this are rejected (a real one is a few KiB).
pub const MAX_THEME_FILE_SIZE: u64 = 1 << 20;

/// The directory next to the config file that theme files are looked up
/// in by name.
pub const THEMES_DIR: &str = "themes";

/// Extensions of theme files (a file without one is fine too).
const EXTENSIONS: &[&str] = &["toml", "itermcolors", "conf"];

/// Entries of the themes directory looked at, at most.
const MAX_DIR_ENTRIES: usize = 10_000;

/// Elements of an `.itermcolors` file parsed, at most.
const MAX_XML_NODES: u32 = 100_000;

/// A theme file could not be used.
#[derive(Debug, thiserror::Error)]
pub enum ThemeFileError {
    /// Reading the file failed.
    #[error("cannot read {}: {source}", .path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// The cause.
        #[source]
        source: io::Error,
    },
    /// The file is larger than [`MAX_THEME_FILE_SIZE`].
    #[error("{} is too large (over {} KiB)", .path.display(), MAX_THEME_FILE_SIZE >> 10)]
    TooLarge {
        /// The file.
        path: PathBuf,
    },
    /// The file is not a theme in a known format.
    #[error("{}: {message}", .path.display())]
    Invalid {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
}

/// A theme file in a themes directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeFile {
    /// The name that selects it: the file name without the extension.
    pub name: String,
    /// The file.
    pub path: PathBuf,
}

/// The themes directory next to the config file `config`.
pub fn themes_dir(config: &Path) -> Option<PathBuf> {
    config.parent().map(|dir| dir.join(THEMES_DIR))
}

/// The theme files in the directory `dir`, by name. A missing directory
/// has none.
pub fn theme_files(dir: &Path) -> Vec<ThemeFile> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<ThemeFile> = entries
        .take(MAX_DIR_ENTRIES)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file() || t.is_symlink()))
        .filter_map(|e| {
            let path = e.path();
            let name = theme_name(&path)?;
            Some(ThemeFile { name, path })
        })
        .collect();
    files.sort_by_key(|f| f.name.to_lowercase());
    files
}

/// The name a file in the themes directory is selected by, if it can be
/// a theme file: its name without a known extension. Hidden files are
/// not.
fn theme_name(path: &Path) -> Option<String> {
    let file_name = path.file_name()?.to_str()?;
    if file_name.starts_with('.') {
        return None;
    }
    match path.extension().and_then(|e| e.to_str()) {
        None => Some(file_name.to_owned()),
        Some(ext) if EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) => {
            Some(path.file_stem()?.to_str()?.to_owned())
        }
        // `Monokai Pro (Filter Octagon)` or `One.Dark` without an
        // extension of ours: the whole name.
        Some(_) => Some(file_name.to_owned()),
    }
}

/// Whether a `theme` value is a path rather than a name: it has a `/`,
/// starts with `~` or ends with a theme file extension.
pub fn is_theme_path(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.contains('/')
        || name.contains(std::path::MAIN_SEPARATOR)
        || name.starts_with('~')
        || EXTENSIONS.iter().any(|e| lower.ends_with(&format!(".{e}")))
}

/// The file the theme `name` refers to, as the loader finds it when no
/// built-in theme has that name: a path (relative ones to `config_dir`,
/// the config file's directory), or a file in `config_dir/themes` with
/// that name (matched as built-in theme names are). `None` if it is no
/// path and no such file exists.
pub fn resolve(name: &str, config_dir: Option<&Path>) -> Option<PathBuf> {
    if is_theme_path(name) {
        let path = expand_tilde(Path::new(name), home_dir().as_deref());
        return Some(match config_dir {
            Some(dir) if path.is_relative() => dir.join(path),
            _ => path,
        });
    }
    let dir = config_dir?.join(THEMES_DIR);
    theme_files(&dir)
        .into_iter()
        .find(|f| same_name(&f.name, name))
        .map(|f| f.path)
}

/// Read the theme file at `path`, in any of the formats.
pub fn load_theme_file(path: &Path) -> Result<Colors, ThemeFileError> {
    let read_error = |source| ThemeFileError::Read {
        path: path.to_owned(),
        source,
    };
    let file = File::open(path).map_err(read_error)?;
    let mut bytes = Vec::new();
    file.take(MAX_THEME_FILE_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() as u64 > MAX_THEME_FILE_SIZE {
        return Err(ThemeFileError::TooLarge {
            path: path.to_owned(),
        });
    }
    let invalid = |message: String| ThemeFileError::Invalid {
        path: path.to_owned(),
        message,
    };
    if bytes.starts_with(b"bplist") {
        return Err(invalid(
            "a binary property list; convert it to XML (plutil -convert xml1)".into(),
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| invalid("not UTF-8 text".into()))?;
    parse_theme(&text, path).map_err(invalid)
}

/// The colours of the theme file text `text`; `path` picks the format by
/// its extension.
pub(crate) fn parse_theme(text: &str, path: &Path) -> Result<Colors, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("itermcolors") => from_plist(text),
        Some("toml") => {
            let table: Table = text
                .parse()
                .map_err(|e: toml::de::Error| format!("not valid TOML: {}", e.message()))?;
            from_toml(&table)
        }
        Some("conf") => from_key_values(text).map(|p| p.colors()),
        _ => {
            let start = text.trim_start();
            if start.starts_with("<?xml")
                || start.starts_with("<!DOCTYPE")
                || start.starts_with("<plist")
            {
                return from_plist(text);
            }
            match text.parse::<Table>() {
                Ok(table) if is_toml_theme(&table) => from_toml(&table),
                _ => from_key_values(text).map(|p| p.colors()),
            }
        }
    }
}

/// Whether a TOML table looks like a meltty or Alacritty theme (Ghostty's
/// `background = 123456` parses as TOML too).
fn is_toml_theme(table: &Table) -> bool {
    ["colors", "normal", "primary"]
        .iter()
        .any(|k| table.get(*k).is_some_and(Value::is_table))
        || table.get("foreground").is_some_and(Value::is_str)
}

// ------------------------------------------------------------- colours

/// A colour written as `#rrggbb`, `#rgb`, `rrggbb` or `0xrrggbb`.
fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim().trim_matches('"').trim_matches('\'');
    let hex = s
        .strip_prefix('#')
        .or_else(|| s.strip_prefix("0x"))
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        3 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
            Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
        }
        _ => None,
    }
}

/// The ANSI colour names in palette order.
const ANSI_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

/// What a theme file gives for one of the optional colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// Not given, or `none`: derived.
    Unset,
    /// A colour.
    Color(u32),
    /// The theme's foreground.
    Foreground,
    /// The theme's background.
    Background,
}

impl Slot {
    fn parse(value: &str) -> Option<Slot> {
        let v = value.trim().trim_matches('"');
        Some(match v.to_ascii_lowercase().as_str() {
            "none" => Slot::Unset,
            "foreground" | "cell-foreground" | "cellforeground" => Slot::Foreground,
            "background" | "cell-background" | "cellbackground" => Slot::Background,
            _ => Slot::Color(parse_hex(v)?),
        })
    }

    fn resolve(self, foreground: u32, background: u32) -> Option<u32> {
        match self {
            Slot::Unset => None,
            Slot::Color(c) => Some(c),
            Slot::Foreground => Some(foreground),
            Slot::Background => Some(background),
        }
    }
}

/// The parts of a palette as read, before the required ones are checked.
#[derive(Debug, Default)]
struct Parts {
    foreground: Option<u32>,
    background: Option<u32>,
    cursor: Option<Slot>,
    cursor_text: Option<Slot>,
    selection_background: Option<Slot>,
    selection_foreground: Option<Slot>,
    ansi: [Option<u32>; 16],
}

impl Parts {
    /// Whether no colour at all was read.
    fn is_empty(&self) -> bool {
        self.foreground.is_none()
            && self.background.is_none()
            && self.ansi.iter().all(Option::is_none)
    }

    /// The foreground, background and ANSI colours not given, from the
    /// default dark theme, or the light one for a light background.
    fn fill_from_default(&mut self) {
        let light = self
            .background
            .is_some_and(|bg| Appearance::of_background(Rgb::from_hex(bg)) == Appearance::Light);
        let name = if light {
            DEFAULT_LIGHT_THEME
        } else {
            DEFAULT_DARK_THEME
        };
        let Some(base) = crate::theme::builtin_theme(name) else {
            return;
        };
        self.foreground.get_or_insert(base.foreground.to_hex());
        self.background.get_or_insert(base.background.to_hex());
        let ansi = base
            .normal
            .to_array()
            .into_iter()
            .chain(base.bright.to_array());
        for (slot, color) in self.ansi.iter_mut().zip(ansi) {
            slot.get_or_insert(color.to_hex());
        }
    }

    /// The palette, or which required colours are missing (named as
    /// `name(i)` names ANSI colour `i`).
    fn palette(&self, name: impl Fn(usize) -> String) -> Result<Palette, String> {
        let mut missing = Vec::new();
        if self.foreground.is_none() {
            missing.push("foreground".to_owned());
        }
        if self.background.is_none() {
            missing.push("background".to_owned());
        }
        for (i, c) in self.ansi.iter().enumerate() {
            if c.is_none() {
                missing.push(name(i));
            }
        }
        let (Some(foreground), Some(background)) = (self.foreground, self.background) else {
            return Err(format!("missing {}", missing.join(", ")));
        };
        if !missing.is_empty() {
            return Err(format!("missing {}", missing.join(", ")));
        }
        let slot = |s: Option<Slot>| s.and_then(|s| s.resolve(foreground, background));
        Ok(Palette {
            foreground,
            background,
            cursor: slot(self.cursor),
            cursor_text: slot(self.cursor_text),
            selection_background: slot(self.selection_background),
            selection_foreground: slot(self.selection_foreground),
            ansi: self.ansi.map(|c| c.unwrap_or_default()),
        })
    }
}

// ---------------------------------------------------------------- TOML

/// meltty's format, or Alacritty's.
fn from_toml(table: &Table) -> Result<Colors, String> {
    let table = match table.get("colors") {
        Some(Value::Table(colors)) => colors,
        _ => table,
    };
    if table.get("primary").is_some_and(Value::is_table) {
        return from_alacritty(table);
    }
    let color = |key: &str, value: Option<&Value>| -> Result<Option<u32>, String> {
        match value {
            None => Ok(None),
            Some(Value::String(s)) => parse_hex(s)
                .map(Some)
                .ok_or_else(|| format!("`{key}`: `{s}` is not a colour")),
            Some(other) => Err(format!(
                "`{key}`: expected a colour, found {}",
                other.type_str()
            )),
        }
    };
    let slot = |key: &str| -> Result<Option<Slot>, String> {
        Ok(color(key, table.get(key))?.map(Slot::Color))
    };
    let mut parts = Parts {
        foreground: color("foreground", table.get("foreground"))?,
        background: color("background", table.get("background"))?,
        cursor: slot("cursor")?,
        cursor_text: slot("cursor_text")?,
        selection_background: slot("selection_background")?,
        selection_foreground: slot("selection_foreground")?,
        ansi: [None; 16],
    };
    for (half, offset) in [("normal", 0), ("bright", 8)] {
        let sub = table.get(half).and_then(Value::as_table);
        for (i, name) in ANSI_NAMES.iter().enumerate() {
            let key = format!("{half}.{name}");
            parts.ansi[offset + i] = color(&key, sub.and_then(|t| t.get(*name)))?;
        }
    }
    let palette = parts.palette(|i| format!("{}.{}", half_name(i), ANSI_NAMES[i % 8]))?;
    with_overrides(palette.colors(), table)
}

fn half_name(i: usize) -> &'static str {
    if i < 8 { "normal" } else { "bright" }
}

/// `colors` with the entries of `table` (the keys of `[colors]`) applied:
/// a theme file can set the tab bar, search and other derived colours too.
fn with_overrides(colors: Colors, table: &Table) -> Result<Colors, String> {
    let Ok(Value::Table(mut merged)) = Value::try_from(&colors) else {
        // Invariant: colours serialize (tested in `schema`).
        return Ok(colors);
    };
    crate::load::merge(&mut merged, table);
    Colors::deserialize(Value::Table(merged)).map_err(|e| e.to_string())
}

/// Alacritty's `[colors]`: `primary`, `cursor`, `selection`, `normal`,
/// `bright`.
fn from_alacritty(table: &Table) -> Result<Colors, String> {
    let get = |section: &str, key: &str| -> Result<Option<Slot>, String> {
        let value = table
            .get(section)
            .and_then(Value::as_table)
            .and_then(|t| t.get(key));
        match value {
            None => Ok(None),
            Some(Value::String(s)) => Slot::parse(s)
                .map(Some)
                .ok_or_else(|| format!("`{section}.{key}`: `{s}` is not a colour")),
            Some(other) => Err(format!(
                "`{section}.{key}`: expected a colour, found {}",
                other.type_str()
            )),
        }
    };
    let color = |section: &str, key: &str| -> Result<Option<u32>, String> {
        Ok(match get(section, key)? {
            Some(Slot::Color(c)) => Some(c),
            _ => None,
        })
    };
    let mut parts = Parts {
        foreground: color("primary", "foreground")?,
        background: color("primary", "background")?,
        cursor: get("cursor", "cursor")?,
        cursor_text: get("cursor", "text")?,
        selection_background: get("selection", "background")?,
        selection_foreground: get("selection", "text")?,
        ansi: [None; 16],
    };
    // Alacritty's `CellForeground` for the selection text means "keep the
    // text's colour".
    if parts.selection_foreground == Some(Slot::Foreground) {
        parts.selection_foreground = None;
    }
    for (half, offset) in [("normal", 0), ("bright", 8)] {
        for (i, name) in ANSI_NAMES.iter().enumerate() {
            parts.ansi[offset + i] = color(half, name)?;
        }
    }
    let palette = parts.palette(|i| format!("{}.{}", half_name(i), ANSI_NAMES[i % 8]))?;
    Ok(palette.colors())
}

// ------------------------------------------------------- kitty, Ghostty

/// kitty's `key value` lines or Ghostty's `key = value` lines.
fn from_key_values(text: &str) -> Result<Palette, String> {
    let mut parts = Parts::default();
    let mut recognized = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let (key, value) = match line.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() && !k.trim().contains(char::is_whitespace) => {
                (k.trim(), v.trim())
            }
            _ => match line.split_once(char::is_whitespace) {
                Some((k, v)) => (k, v.trim()),
                None => continue,
            },
        };
        let value = value.trim_matches('"');
        let bad = || format!("`{key}`: `{value}` is not a colour");
        let color = || parse_hex(value).ok_or_else(bad);
        let slot = || Slot::parse(value).ok_or_else(bad);
        match key {
            "foreground" => parts.foreground = Some(color()?),
            "background" => parts.background = Some(color()?),
            "cursor" | "cursor-color" => parts.cursor = Some(slot()?),
            "cursor_text_color" | "cursor-text" => parts.cursor_text = Some(slot()?),
            "selection_background" | "selection-background" => {
                parts.selection_background = Some(slot()?);
            }
            "selection_foreground" | "selection-foreground" => {
                parts.selection_foreground = Some(slot()?);
            }
            "palette" => {
                let (index, c) = value
                    .split_once('=')
                    .ok_or_else(|| format!("`palette = {value}`: expected N=COLOUR"))?;
                let index: usize = index
                    .trim()
                    .parse()
                    .map_err(|_| format!("`palette = {value}`: bad index"))?;
                let c = parse_hex(c).ok_or_else(|| format!("`palette = {value}`: bad colour"))?;
                // Entries past 15 are the 256-colour cube; themes leave it.
                if let Some(entry) = parts.ansi.get_mut(index) {
                    *entry = Some(c);
                }
            }
            _ => {
                let Some(index) = key
                    .strip_prefix("color")
                    .and_then(|n| n.parse::<usize>().ok())
                else {
                    continue;
                };
                if let Some(entry) = parts.ansi.get_mut(index) {
                    *entry = Some(color()?);
                }
            }
        }
        recognized = true;
    }
    if !recognized {
        return Err("not a theme file: no colours in a known format".into());
    }
    parts.palette(|i| format!("color{i}"))
}

// -------------------------------------------------------------- iTerm2

/// iTerm2's `.itermcolors` property list.
fn from_plist(text: &str) -> Result<Colors, String> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: MAX_XML_NODES,
        ..roxmltree::ParsingOptions::default()
    };
    let doc = roxmltree::Document::parse_with_options(text, options)
        .map_err(|e| format!("not a property list: {e}"))?;
    let dict = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("dict"))
        .ok_or("not a property list of colours")?;
    let entries = dict_entries(dict);
    // iTerm2 3.5 saves `(Dark)` and `(Light)` variants of each colour when
    // a profile has separate ones; the plain name comes first.
    let find = |name: &str| -> Result<Option<u32>, String> {
        for key in [
            name.to_owned(),
            format!("{name} (Dark)"),
            format!("{name} (Light)"),
        ] {
            if let Some(&(_, node)) = entries.iter().find(|(k, _)| *k == key) {
                return plist_color(node)
                    .map(Some)
                    .ok_or_else(|| format!("`{key}` is not a colour"));
            }
        }
        Ok(None)
    };
    let slot = |name: &str| -> Result<Option<Slot>, String> { Ok(find(name)?.map(Slot::Color)) };
    let mut parts = Parts {
        foreground: find("Foreground Color")?,
        background: find("Background Color")?,
        cursor: slot("Cursor Color")?,
        cursor_text: slot("Cursor Text Color")?,
        selection_background: slot("Selection Color")?,
        selection_foreground: slot("Selected Text Color")?,
        ansi: [None; 16],
    };
    for (i, c) in parts.ansi.iter_mut().enumerate() {
        *c = find(&format!("Ansi {i} Color"))?;
    }
    // A preset may leave colours out: they keep meltty's own, of the dark
    // or light default by the background, as iTerm2 keeps its own.
    if parts.is_empty() {
        return Err("no colours in it".to_owned());
    }
    parts.fill_from_default();
    Ok(parts.palette(|i| format!("Ansi {i} Color"))?.colors())
}

/// The `<key>`s of a plist `<dict>` with the element after each.
fn dict_entries<'a, 'i>(dict: roxmltree::Node<'a, 'i>) -> Vec<(&'a str, roxmltree::Node<'a, 'i>)> {
    let mut out = Vec::new();
    let mut elements = dict.children().filter(roxmltree::Node::is_element);
    while let Some(key) = elements.next() {
        if !key.has_tag_name("key") {
            continue;
        }
        let Some(value) = elements.next() else {
            break;
        };
        out.push((key.text().unwrap_or_default(), value));
    }
    out
}

/// The colour of a plist colour `<dict>`: components 0 to 1 in its
/// `Color Space`, converted to sRGB. `sRGB` and `P3` are what they say;
/// anything else (`Calibrated`, or no colour space, as in older files) is
/// calibrated RGB, as iTerm2 reads it.
fn plist_color(node: roxmltree::Node<'_, '_>) -> Option<u32> {
    if !node.has_tag_name("dict") {
        return None;
    }
    let entries = dict_entries(node);
    let component = |name: &str| -> Option<f64> {
        let (_, value) = entries.iter().find(|(k, _)| *k == name)?;
        let v: f64 = value.text()?.trim().parse().ok()?;
        Some(if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        })
    };
    let rgb = [
        component("Red Component")?,
        component("Green Component")?,
        component("Blue Component")?,
    ];
    let space = entries
        .iter()
        .find(|(k, _)| *k == "Color Space")
        .and_then(|(_, v)| v.text())
        .unwrap_or_default();
    let [r, g, b] = if space.eq_ignore_ascii_case("sRGB") {
        rgb
    } else if space.eq_ignore_ascii_case("P3") {
        p3_to_srgb(rgb)
    } else {
        calibrated_to_srgb(rgb)
    };
    let channel = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u32;
    Some((channel(r) << 16) | (channel(g) << 8) | channel(b))
}

/// Display P3 to sRGB (both with the sRGB transfer function, D65), out of
/// gamut colours clipped.
fn p3_to_srgb(p3: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = p3.map(srgb_linear);
    [
        srgb_encoded(1.224_940_2 * r - 0.224_940_2 * g),
        srgb_encoded(-0.042_056_9 * r + 1.042_056_9 * g),
        srgb_encoded(-0.019_637_6 * r - 0.078_636_0 * g + 1.098_273_6 * b),
    ]
}

/// macOS's calibrated RGB (Apple's Generic RGB, what iTerm2 takes a colour
/// without a colour space for) to sRGB, as macOS converts it: Generic
/// RGB's tone curve (a line of slope 1/16 below 1/32, gamma 1.8 above)
/// to linear light, the matrix between the two spaces' primaries (white
/// stays white), out of gamut colours clipped. So `#1e1e1e` shows as
/// `#282828`: files written for iTerm2 in calibrated RGB look as they do
/// there.
fn calibrated_to_srgb(rgb: [f64; 3]) -> [f64; 3] {
    fn linear(v: f64) -> f64 {
        if v < 1.0 / 32.0 {
            v / 16.0
        } else {
            v.powf(1.8)
        }
    }
    let [r, g, b] = rgb.map(linear);
    [
        srgb_encoded(1.025_241_9 * r - 0.026_545_2 * g + 0.001_303_6 * b),
        srgb_encoded(0.019_400_8 * r + 0.948_008_9 * g + 0.032_590_4 * b),
        srgb_encoded(-0.001_762_1 * r - 0.001_434_5 * g + 1.003_196_7 * b),
    ]
}

/// The linear light of a component encoded with the sRGB transfer
/// function.
fn srgb_linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear light encoded with the sRGB transfer function, clipped to 0–1.
fn srgb_encoded(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgb;

    const DRACULA_ANSI: [u32; 16] = [
        0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2, 0x6272a4,
        0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
    ];

    fn rgb(hex: u32) -> Rgb {
        Rgb::from_hex(hex)
    }

    fn check_dracula(colors: &Colors) {
        assert_eq!(colors.foreground, rgb(0xf8f8f2));
        assert_eq!(colors.background, rgb(0x282a36));
        assert_eq!(colors.selection_background, rgb(0x44475a));
        let ansi: Vec<Rgb> = colors
            .normal
            .to_array()
            .into_iter()
            .chain(colors.bright.to_array())
            .collect();
        assert_eq!(ansi, DRACULA_ANSI.map(rgb));
    }

    fn parse(text: &str, name: &str) -> Result<Colors, String> {
        parse_theme(text, Path::new(name))
    }

    const KITTY: &str = "\
# vim:ft=kitty
## name: Dracula
foreground            #f8f8f2
background            #282a36
selection_foreground  #ffffff
selection_background  #44475a
cursor #f8f8f2
cursor_text_color background
color0  #21222c
color8  #6272a4
color1  #ff5555
color9  #ff6e6e
color2  #50fa7b
color10 #69ff94
color3  #f1fa8c
color11 #ffffa5
color4  #bd93f9
color12 #d6acff
color5  #ff79c6
color13 #ff92df
color6  #8be9fd
color14 #a4ffff
color7  #f8f8f2
color15 #ffffff
color16 #ffb86c
active_tab_foreground   #282a36
";

    #[test]
    fn reads_kitty_themes() {
        let colors = parse(KITTY, "dracula.conf").unwrap();
        check_dracula(&colors);
        assert_eq!(colors.selection_foreground, Some(rgb(0xffffff)));
        assert_eq!(colors.cursor_text, rgb(0x282a36));
        // The same without the extension.
        check_dracula(&parse(KITTY, "Dracula").unwrap());
        let none = KITTY.replace("selection_foreground  #ffffff", "selection_foreground none");
        assert_eq!(parse(&none, "d.conf").unwrap().selection_foreground, None);
    }

    /// A theme in the layout of Dracula's kitty themes (dracula/kitty),
    /// which Dracula PRO's kitty files share: comments, upper-case hex,
    /// `cursor_text_color background` and keys for kitty's own chrome
    /// (marks, borders, tabs) that a terminal theme does not need.
    const DRACULA_KITTY_TEMPLATE: &str = "\
# Dracula Theme for Kitty
# https://draculatheme.com/kitty
#
# Installation instructions:
#
#  cp dracula.conf ~/.config/kitty/
#  echo \"include dracula.conf\" >> ~/.config/kitty/kitty.conf

foreground            #F8F8F2
background            #282A36
selection_foreground  #ffffff
selection_background  #44475a

url_color #8be9fd

# black
color0  #21222c
color8  #6272a4

# red
color1  #ff5555
color9  #ff6e6e

# green
color2  #50fa7b
color10 #69ff94

# yellow
color3  #f1fa8c
color11 #ffffa5

# blue
color4  #bd93f9
color12 #d6acff

# magenta
color5  #ff79c6
color13 #ff92df

# cyan
color6  #8be9fd
color14 #a4ffff

# white
color7  #f8f8f2
color15 #ffffff

# Cursor colors
cursor            #f8f8f2
cursor_text_color background

# Tab bar colors
active_tab_foreground   #282a36
active_tab_background   #f8f8f2
inactive_tab_foreground #282a36
inactive_tab_background #6272a4

# Marks
mark1_foreground #282a36
mark1_background #ff5555

# Splits/Windows
active_border_color #f8f8f2
inactive_border_color #6272a4
";

    #[test]
    fn reads_the_layout_of_dracula_s_kitty_themes() {
        // As a bought Dracula PRO's files are named and selected.
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join(THEMES_DIR);
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("dracula-pro.conf"), DRACULA_KITTY_TEMPLATE).unwrap();
        let file = resolve("Dracula Pro", Some(dir.path())).expect("found by name");
        let colors = load_theme_file(&file).unwrap();
        check_dracula(&colors);
        assert_eq!(colors.cursor, rgb(0xf8f8f2));
        assert_eq!(colors.cursor_text, rgb(0x282a36), "the background");
        assert_eq!(colors.selection_foreground, Some(rgb(0xffffff)));
    }

    #[test]
    fn reads_ghostty_themes() {
        let mut text = String::from("# Dracula\n");
        for (i, c) in DRACULA_ANSI.iter().enumerate() {
            text.push_str(&format!("palette = {i}=#{c:06x}\n"));
        }
        text.push_str(
            "background = 282a36\nforeground = f8f8f2\ncursor-color = f8f8f2\n\
             cursor-text = 282a36\nselection-background = 44475a\n\
             selection-foreground = ffffff\n",
        );
        let colors = parse(&text, "Dracula").unwrap();
        check_dracula(&colors);
        assert_eq!(colors.cursor, rgb(0xf8f8f2));
    }

    const ITERM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
@ENTRIES@
</dict>
</plist>
"#;

    fn iterm_entry(key: &str, hex: u32, space: &str) -> String {
        let c = |shift: u32| f64::from((hex >> shift) & 0xff) / 255.0;
        iterm_components(key, [c(16), c(8), c(0)], space)
    }

    /// A colour entry; `space` `""` leaves the colour space out.
    fn iterm_components(key: &str, [r, g, b]: [f64; 3], space: &str) -> String {
        let space = if space.is_empty() {
            String::new()
        } else {
            format!("\t\t<key>Color Space</key>\n\t\t<string>{space}</string>\n")
        };
        format!(
            "\t<key>{key}</key>\n\t<dict>\n\t\t<key>Alpha Component</key>\n\t\t<real>1</real>\n\
             \t\t<key>Blue Component</key>\n\t\t<real>{b}</real>\n{space}\
             \t\t<key>Green Component</key>\n\t\t<real>{g}</real>\n\
             \t\t<key>Red Component</key>\n\t\t<real>{r}</real>\n\t</dict>\n"
        )
    }

    fn iterm_file(suffix: &str, space: &str) -> String {
        let mut entries = String::new();
        for (i, c) in DRACULA_ANSI.iter().enumerate() {
            entries.push_str(&iterm_entry(&format!("Ansi {i} Color{suffix}"), *c, space));
        }
        for (key, c) in [
            ("Foreground Color", 0xf8f8f2),
            ("Background Color", 0x282a36),
            ("Selection Color", 0x44475a),
            ("Cursor Color", 0xf8f8f2),
            ("Bold Color", 0xffffff),
        ] {
            entries.push_str(&iterm_entry(&format!("{key}{suffix}"), c, space));
        }
        ITERM.replace("@ENTRIES@", &entries)
    }

    #[test]
    fn reads_itermcolors() {
        let colors = parse(&iterm_file("", "sRGB"), "Dracula.itermcolors").unwrap();
        check_dracula(&colors);
        assert_eq!(colors.cursor, rgb(0xf8f8f2));
        // Unknown extension: told by its content.
        check_dracula(&parse(&iterm_file("", "sRGB"), "Dracula").unwrap());
        // iTerm2 3.5's light and dark variants.
        check_dracula(&parse(&iterm_file(" (Dark)", "sRGB"), "d.itermcolors").unwrap());
    }

    #[test]
    fn itermcolors_keeps_the_colours_it_leaves_out() {
        // Only the foreground, the background and two ANSI colours.
        let mut entries = String::new();
        for (key, c) in [
            ("Foreground Color", 0xf8f8f2),
            ("Background Color", 0x282a36),
            ("Ansi 1 Color", 0xff5555),
            ("Ansi 9 Color", 0xff6e6e),
        ] {
            entries.push_str(&iterm_entry(key, c, "sRGB"));
        }
        let colors = parse(&ITERM.replace("@ENTRIES@", &entries), "p.itermcolors").unwrap();
        assert_eq!(colors.foreground, rgb(0xf8f8f2));
        assert_eq!(colors.normal.red, rgb(0xff5555));
        assert_eq!(colors.bright.red, rgb(0xff6e6e));
        let dark = crate::theme::builtin_theme(DEFAULT_DARK_THEME).unwrap();
        assert_eq!(colors.normal.green, dark.normal.green);
        assert_eq!(colors.bright.white, dark.bright.white);
        // Nothing in it is no preset.
        let empty = parse(&ITERM.replace("@ENTRIES@", ""), "p.itermcolors");
        assert!(empty.unwrap_err().contains("no colours"));
    }

    /// Calibrated colours, and colours without a colour space, are
    /// converted to sRGB as macOS converts them for iTerm2.
    #[test]
    fn converts_calibrated_colours() {
        let srgb = |calibrated: u32| {
            let c = |shift: u32| f64::from((calibrated >> shift) & 0xff) / 255.0;
            let [r, g, b] = calibrated_to_srgb([c(16), c(8), c(0)]);
            let channel = |v: f64| (v * 255.0).round() as u32;
            (channel(r) << 16) | (channel(g) << 8) | channel(b)
        };
        // NSColor(calibratedRed:green:blue:alpha:).usingColorSpace(.sRGB)
        // on macOS 26. The first five are gruvbox-contrib's
        // gruvbox-dark.itermcolors, which is gruvbox's palette in
        // calibrated RGB.
        for (calibrated, want) in [
            (0x1e1e1e, 0x282828),
            (0xbe0f17, 0xcc241d),
            (0xaab01e, 0xb8bb26),
            (0x719586, 0x83a598),
            (0xe6d4a3, 0xebdbb2),
            (0x050505, 0x040404),
            (0x808080, 0x929292),
            (0xff0000, 0xff2600),
            (0x00ff00, 0x00f900),
            (0x0000ff, 0x0433ff),
            (0xffffff, 0xffffff),
            (0x000000, 0x000000),
        ] {
            assert_eq!(srgb(calibrated), want, "{calibrated:06x}");
        }
        // The whole of that file (its components to six places) is
        // gruvbox's palette, as built in.
        let file = |space: &str| {
            let components = [
                [0.900612, 0.829899, 0.638739],
                [0.117599, 0.117596, 0.117598],
                [0.117599, 0.117596, 0.117598],
                [0.745291, 0.058792, 0.090684],
                [0.525916, 0.530619, 0.082895],
                [0.801267, 0.532541, 0.103290],
                [0.216947, 0.450083, 0.458668],
                [0.626856, 0.296043, 0.451037],
                [0.340540, 0.556078, 0.341289],
                [0.592609, 0.531056, 0.443202],
                [0.498896, 0.439344, 0.379621],
                [0.967447, 0.188805, 0.157636],
                [0.665749, 0.690620, 0.116615],
                [0.969497, 0.692669, 0.144479],
                [0.442897, 0.585344, 0.525371],
                [0.780970, 0.438836, 0.538484],
                [0.490724, 0.712575, 0.411429],
                [0.900612, 0.829899, 0.638739],
            ];
            let keys = ["Foreground Color".to_owned(), "Background Color".to_owned()]
                .into_iter()
                .chain((0..16).map(|i| format!("Ansi {i} Color")));
            let entries: String = keys
                .zip(components)
                .map(|(key, c)| iterm_components(&key, c, space))
                .collect();
            ITERM.replace("@ENTRIES@", &entries)
        };
        let gruvbox = crate::theme::builtin_theme("Gruvbox Dark Medium").unwrap();
        for space in ["Calibrated", ""] {
            let colors = parse(&file(space), "gruvbox-dark.itermcolors").unwrap();
            assert_eq!(colors.background, gruvbox.background, "{space:?}");
            assert_eq!(colors.foreground, gruvbox.foreground, "{space:?}");
            assert_eq!(colors.normal, gruvbox.normal, "{space:?}");
            assert_eq!(colors.bright, gruvbox.bright, "{space:?}");
        }
    }

    #[test]
    fn converts_display_p3() {
        // P3 white and black stay; P3 red is outside sRGB (clipped).
        assert_eq!(
            p3_to_srgb([1.0, 1.0, 1.0]).map(|v| (v * 255.0).round()),
            [255.0; 3]
        );
        assert_eq!(p3_to_srgb([0.0, 0.0, 0.0]), [0.0; 3]);
        assert_eq!(
            p3_to_srgb([1.0, 0.0, 0.0]).map(|v| (v * 255.0).round()),
            [255.0, 0.0, 0.0]
        );
        // A mid grey is the same in both.
        let grey = p3_to_srgb([0.5, 0.5, 0.5]);
        assert!(grey.iter().all(|v| (v - 0.5).abs() < 0.001), "{grey:?}");
        let colors = parse(&iterm_file("", "P3"), "d.itermcolors").unwrap();
        // Converted: Dracula's green as P3 is beyond sRGB's (its red is
        // clipped); its near-grey background hardly moves.
        assert_eq!(colors.normal.green.r, 0);
        assert!(
            colors.background.r.abs_diff(0x28) <= 2,
            "{}",
            colors.background
        );
    }

    #[test]
    fn reads_meltty_toml() {
        let mut text = String::from("foreground = \"#f8f8f2\"\nbackground = \"#282a36\"\n");
        text.push_str("selection_background = \"#44475a\"\ndivider = \"#ff0000\"\n");
        for (half, offset) in [("normal", 0), ("bright", 8)] {
            text.push_str(&format!("[{half}]\n"));
            for (i, name) in ANSI_NAMES.iter().enumerate() {
                text.push_str(&format!("{name} = \"#{:06x}\"\n", DRACULA_ANSI[offset + i]));
            }
        }
        text.push_str("[tab_bar]\nbackground = \"#000\"\n");
        let colors = parse(&text, "mine.toml").unwrap();
        check_dracula(&colors);
        assert_eq!(colors.divider, rgb(0xff0000));
        assert_eq!(colors.tab_bar.background, rgb(0));
        // Derived where not given.
        assert_eq!(colors.cursor, colors.foreground);
        // In a [colors] table, and without the extension.
        let nested = format!(
            "[colors]\n{}",
            text.replace("[normal]", "[colors.normal]")
                .replace("[bright]", "[colors.bright]")
                .replace("[tab_bar]", "[colors.tab_bar]")
        );
        check_dracula(&parse(&nested, "mine").unwrap());
    }

    #[test]
    fn reads_alacritty_toml() {
        let mut text = String::from(
            "[colors.primary]\nbackground = \"0x282a36\"\nforeground = \"#f8f8f2\"\n\
             [colors.cursor]\ntext = \"CellBackground\"\ncursor = \"CellForeground\"\n\
             [colors.selection]\ntext = \"CellForeground\"\nbackground = \"#44475a\"\n",
        );
        for (half, offset) in [("normal", 0), ("bright", 8)] {
            text.push_str(&format!("[colors.{half}]\n"));
            for (i, name) in ANSI_NAMES.iter().enumerate() {
                text.push_str(&format!(
                    "{name} = \"0x{:06x}\"\n",
                    DRACULA_ANSI[offset + i]
                ));
            }
        }
        let colors = parse(&text, "dracula.toml").unwrap();
        check_dracula(&colors);
        assert_eq!(colors.selection_foreground, None);
        assert_eq!(colors.cursor, rgb(0xf8f8f2));
        assert_eq!(colors.cursor_text, rgb(0x282a36));
    }

    #[test]
    fn bad_files_say_what_is_wrong() {
        let missing = parse("foreground #fff\nbackground #000\ncolor0 #000\n", "x.conf");
        let m = missing.unwrap_err();
        assert!(m.starts_with("missing color1, color2"), "{m}");
        assert!(
            parse("color3 #12345\n", "x.conf")
                .unwrap_err()
                .contains("color3")
        );
        assert!(
            parse("hello\n", "x")
                .unwrap_err()
                .contains("not a theme file")
        );
        assert!(parse("<plist><array/></plist>", "x.itermcolors").is_err());
        assert!(
            parse("<plist><dict>", "x.itermcolors")
                .unwrap_err()
                .contains("property list")
        );
        assert!(
            parse("foreground = 1\n", "x.toml")
                .unwrap_err()
                .contains("foreground")
        );
        assert!(parse("[normal\n", "x.toml").unwrap_err().contains("TOML"));
        let m = parse("foreground = \"#fff\"\n", "x.toml").unwrap_err();
        assert!(
            m.contains("background") && m.contains("normal.black"),
            "{m}"
        );
        // A billion laughs is refused, not expanded.
        let laughs = "<?xml version=\"1.0\"?><!DOCTYPE lolz [<!ENTITY lol \"lol\">\
            <!ENTITY lol2 \"&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;\">\
            <!ENTITY lol3 \"&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;\">\
            <!ENTITY lol4 \"&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;\">\
            <!ENTITY lol5 \"&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;\">]>\
            <plist><dict><key>&lol5;</key></dict></plist>";
        assert!(parse(laughs, "x.itermcolors").is_err());
    }

    #[test]
    fn hex_colours() {
        assert_eq!(parse_hex("#ff8000"), Some(0xff8000));
        assert_eq!(parse_hex("FF8000"), Some(0xff8000));
        assert_eq!(parse_hex("0xff8000"), Some(0xff8000));
        assert_eq!(parse_hex("#f80"), Some(0xff8800));
        assert_eq!(parse_hex("\"#f80\""), Some(0xff8800));
        assert_eq!(parse_hex("#ff80"), None);
        assert_eq!(parse_hex("red"), None);
        assert_eq!(parse_hex("#ééé"), None);
    }

    #[test]
    fn paths_and_names() {
        assert!(is_theme_path("~/themes/x.toml"));
        assert!(is_theme_path("themes/x"));
        assert!(is_theme_path("Dracula.itermcolors"));
        assert!(is_theme_path("x.CONF"));
        assert!(!is_theme_path("Dracula Pro"));
        assert_eq!(
            theme_name(Path::new("/t/Dracula Pro.itermcolors")).as_deref(),
            Some("Dracula Pro")
        );
        assert_eq!(
            theme_name(Path::new("/t/Builtin Dark")).as_deref(),
            Some("Builtin Dark")
        );
        assert_eq!(
            theme_name(Path::new("/t/One.Dark")).as_deref(),
            Some("One.Dark")
        );
        assert_eq!(theme_name(Path::new("/t/.DS_Store")), None);
    }

    #[test]
    fn finds_files_in_the_themes_dir() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join(THEMES_DIR);
        fs::create_dir(&themes).unwrap();
        fs::write(
            themes.join("Dracula Pro.itermcolors"),
            iterm_file("", "sRGB"),
        )
        .unwrap();
        fs::write(themes.join("mine.conf"), KITTY).unwrap();
        fs::write(themes.join(".hidden"), KITTY).unwrap();
        let files = theme_files(&themes);
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Dracula Pro", "mine"]);
        let config_dir = Some(dir.path());
        assert_eq!(
            resolve("dracula-pro", config_dir),
            Some(themes.join("Dracula Pro.itermcolors"))
        );
        assert_eq!(resolve("Mine", config_dir), Some(themes.join("mine.conf")));
        assert_eq!(resolve("nope", config_dir), None);
        assert_eq!(resolve("nope", None), None);
        // Paths are relative to the config file's directory.
        assert_eq!(
            resolve("themes/mine.conf", config_dir),
            Some(themes.join("mine.conf"))
        );
        assert_eq!(
            resolve("/abs/x.toml", config_dir),
            Some(PathBuf::from("/abs/x.toml"))
        );
        check_dracula(&load_theme_file(&themes.join("Dracula Pro.itermcolors")).unwrap());
        check_dracula(&load_theme_file(&themes.join("mine.conf")).unwrap());
        assert!(matches!(
            load_theme_file(&themes.join("nope.conf")),
            Err(ThemeFileError::Read { .. })
        ));
        let big = themes.join("big.conf");
        fs::write(&big, vec![b'#'; MAX_THEME_FILE_SIZE as usize + 1]).unwrap();
        assert!(matches!(
            load_theme_file(&big),
            Err(ThemeFileError::TooLarge { .. })
        ));
        let binary = themes.join("b.itermcolors");
        fs::write(&binary, b"bplist00\x00\x01").unwrap();
        assert!(
            load_theme_file(&binary)
                .unwrap_err()
                .to_string()
                .contains("plutil")
        );
        let latin1 = themes.join("l.conf");
        fs::write(&latin1, b"foreground #fff \xe9\n").unwrap();
        assert!(
            load_theme_file(&latin1)
                .unwrap_err()
                .to_string()
                .contains("UTF-8")
        );
    }
}
