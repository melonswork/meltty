//! Reading a config file: TOML text → [`Config`], with every problem
//! reported and located, and none of them fatal for the program.
//!
//! # Fallback rules
//!
//! - **Missing file**: the defaults, no diagnostics.
//! - **Unreadable file, invalid UTF-8, TOML syntax error**: a
//!   [`ConfigError`]; nothing from the file is used. At startup the app runs
//!   with the defaults and shows the error; on a live reload it keeps the
//!   configuration it is running with.
//! - **Invalid value** (wrong type, out of range, unknown name, bad colour,
//!   bad key combo …): a [`Severity::Error`] diagnostic, and *only that
//!   value* falls back to its default. An invalid array element rejects
//!   the whole array; an invalid keybinding entry is skipped (the default
//!   binding of that combo, if any, stays). Everything else in the file
//!   still applies.
//! - **Unknown key**: a [`Severity::Warning`]; the key is ignored.
//!
//! The file is merged over the platform defaults (and the selected theme),
//! so every option is optional.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};

use meltty_input::{KeyCombo, KeyComboError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toml::de::{DeTable, DeValue};
use toml::{Table, Value};

use crate::action::Action;
use crate::keybindings::Keybindings;
use crate::keys;
use crate::layouts::{self, RawLayout};
use crate::path::{expand_tilde, home_dir};
use crate::platform::Platform;
use crate::schema::{Colors, Config};
use crate::theme::{self, Appearance, ThemeColors, ThemeMode, ThemeSetting};
use crate::util::{did_you_mean, did_you_mean_ignoring_case, toml_string};

/// Config files larger than this are rejected (a real one is a few KiB).
pub const MAX_CONFIG_FILE_SIZE: u64 = 4 << 20;

/// Upper bound on re-deserialization attempts (one per rejected value).
const MAX_ATTEMPTS: usize = 1000;

pub(crate) const INHERIT_KEY: &str = "keybindings_inherit_defaults";

/// How serious a [`Diagnostic`] is. Neither stops the config from loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// Something was ignored that is probably a mistake (unknown key,
    /// duplicate keybinding).
    Warning,
    /// A value was invalid and its default is used instead.
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Warning => "warning",
            Severity::Error => "error",
        })
    }
}

/// A position in the config file, both 1-based. The column counts
/// characters, not bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Location {
    /// Line number.
    pub line: usize,
    /// Column number.
    pub column: usize,
}

impl Location {
    /// The location of byte `offset` in `src` (clamped to the text).
    pub fn of_offset(src: &str, offset: usize) -> Location {
        let mut offset = offset.min(src.len());
        while !src.is_char_boundary(offset) {
            offset -= 1;
        }
        let before = &src[..offset];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        Location {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}, column {}", self.line, self.column)
    }
}

/// A problem found while loading the config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Warning or error.
    pub severity: Severity,
    /// Dotted path of the offending key (`"window.opacity"`,
    /// `"keybindings.\"cmd+d\""`); empty for problems with the whole file.
    pub key: String,
    /// What is wrong and what is used instead, starting with `key` when
    /// there is one.
    pub message: String,
    /// Byte range of the offending value (or key) in the file.
    pub span: Option<Range<usize>>,
    /// Where `span` starts.
    pub location: Option<Location>,
}

impl fmt::Display for Diagnostic {
    /// `line 3, column 11: window.opacity: 1.5 is out of range, …`
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.location {
            Some(loc) => write!(f, "{loc}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl Diagnostic {
    /// Compiler-style one-line rendering for logs:
    /// `path:3:11: error: window.opacity: …`.
    pub fn render(&self, path: Option<&Path>) -> String {
        let mut out = String::new();
        if let Some(path) = path {
            out.push_str(&path.display().to_string());
            out.push(':');
        }
        if let Some(loc) = self.location {
            out.push_str(&format!("{}:{}:", loc.line, loc.column));
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&format!("{}: {}", self.severity, self.message));
        out
    }
}

/// A loaded configuration and the problems found on the way.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedConfig {
    /// The effective configuration.
    pub config: Config,
    /// Warnings and errors, in file order. Each has already been handled
    /// (ignored or replaced by a default); show them to the user.
    pub diagnostics: Vec<Diagnostic>,
    /// The theme files `theme` named (read or not), so that a change to
    /// them can reload the config.
    pub theme_files: Vec<PathBuf>,
}

impl LoadedConfig {
    /// The defaults for `platform`, with no diagnostics.
    pub fn defaults(platform: Platform) -> LoadedConfig {
        LoadedConfig {
            config: Config::default_for(platform),
            diagnostics: Vec::new(),
            theme_files: Vec::new(),
        }
    }

    /// Whether any diagnostic is an error (some value was rejected).
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }
}

/// The config file could not be used at all.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Reading the file failed (permissions, not UTF-8, a directory …).
    #[error("cannot read config file {}: {source}", .path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// The cause.
        #[source]
        source: io::Error,
    },
    /// The file is larger than [`MAX_CONFIG_FILE_SIZE`].
    #[error(
        "config file {} is too large (over {} MiB)",
        .path.display(),
        MAX_CONFIG_FILE_SIZE >> 20
    )]
    TooLarge {
        /// The file.
        path: PathBuf,
    },
    /// The file is not valid TOML.
    #[error("{}{diagnostic}", path_prefix(.path.as_deref()))]
    Syntax {
        /// The file, when loaded from one.
        path: Option<PathBuf>,
        /// The syntax error, with its location.
        diagnostic: Box<Diagnostic>,
    },
}

fn path_prefix(path: Option<&Path>) -> String {
    path.map(|p| format!("{}: ", p.display()))
        .unwrap_or_default()
}

impl ConfigError {
    /// The file this error is about, if known.
    pub fn path(&self) -> Option<&Path> {
        match self {
            ConfigError::Read { path, .. } | ConfigError::TooLarge { path } => Some(path),
            ConfigError::Syntax { path, .. } => path.as_deref(),
        }
    }

    pub(crate) fn with_path(self, file: &Path) -> ConfigError {
        match self {
            ConfigError::Syntax { diagnostic, .. } => ConfigError::Syntax {
                path: Some(file.to_owned()),
                diagnostic,
            },
            other => other,
        }
    }
}

/// Parse config text for the current platform. See [`parse_for`].
pub fn parse(src: &str) -> Result<LoadedConfig, ConfigError> {
    parse_for(src, Platform::current())
}

/// Parse config text, merging it over the defaults of `platform`.
///
/// Fails only on a TOML syntax error; every other problem becomes a
/// diagnostic (see the [module docs](self) for the fallback rules).
pub fn parse_for(src: &str, platform: Platform) -> Result<LoadedConfig, ConfigError> {
    parse_in(src, platform, None)
}

/// Parse the text of the config file at `path` (see [`parse_for`]): theme
/// files are found next to it.
pub fn parse_at(src: &str, platform: Platform, path: &Path) -> Result<LoadedConfig, ConfigError> {
    parse_in(src, platform, path.parent()).map_err(|e| e.with_path(path))
}

/// [`parse_for`] with theme files looked up in `dir` (the config file's
/// directory), if known.
fn parse_in(
    src: &str,
    platform: Platform,
    dir: Option<&Path>,
) -> Result<LoadedConfig, ConfigError> {
    let doc = DeTable::parse(src).map_err(|e| syntax_error(src, &e))?;
    let user: Table = src.parse().map_err(|e| syntax_error(src, &e))?;
    let mut loader = Loader {
        src,
        doc: doc.get_ref(),
        dir,
        diagnostics: Vec::new(),
        theme_files: Vec::new(),
    };
    let config = loader.load(user, platform);
    let mut diagnostics = loader.diagnostics;
    // File order; problems without a position last.
    diagnostics.sort_by_key(|d| d.span.as_ref().map_or(usize::MAX, |s| s.start));
    Ok(LoadedConfig {
        config,
        diagnostics,
        theme_files: loader.theme_files,
    })
}

/// Load the config file at `path` for the current platform. See
/// [`load_for`].
pub fn load(path: &Path) -> Result<LoadedConfig, ConfigError> {
    load_for(path, Platform::current())
}

/// Load the config file at `path`, merged over the defaults of `platform`.
/// A missing file gives the defaults without diagnostics.
pub fn load_for(path: &Path, platform: Platform) -> Result<LoadedConfig, ConfigError> {
    match read_config_file(path)? {
        None => Ok(LoadedConfig::defaults(platform)),
        Some(src) => parse_at(&src, platform, path),
    }
}

/// The text of the config file at `path` (at most
/// [`MAX_CONFIG_FILE_SIZE`] bytes, UTF-8); `Ok(None)` if it does not
/// exist.
pub fn read_config_text(path: &Path) -> Result<Option<String>, ConfigError> {
    read_config_file(path)
}

/// Read the config file; `Ok(None)` if it does not exist.
pub(crate) fn read_config_file(path: &Path) -> Result<Option<String>, ConfigError> {
    let read_error = |source| ConfigError::Read {
        path: path.to_owned(),
        source,
    };
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(read_error(e)),
    };
    let mut src = String::new();
    file.take(MAX_CONFIG_FILE_SIZE + 1)
        .read_to_string(&mut src)
        .map_err(read_error)?;
    if src.len() as u64 > MAX_CONFIG_FILE_SIZE {
        return Err(ConfigError::TooLarge {
            path: path.to_owned(),
        });
    }
    Ok(Some(src))
}

fn syntax_error(src: &str, e: &toml::de::Error) -> ConfigError {
    let span = e.span();
    ConfigError::Syntax {
        path: None,
        diagnostic: Box::new(Diagnostic {
            severity: Severity::Error,
            key: String::new(),
            message: format!("invalid TOML: {}", e.message().trim_end()),
            location: span.as_ref().map(|s| Location::of_offset(src, s.start)),
            span,
        }),
    }
}

// ---------------------------------------------------------------- paths

/// One step of a path into the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Seg {
    Key(String),
    Index(usize),
}

pub(crate) fn key(k: &str) -> Seg {
    Seg::Key(k.to_owned())
}

fn is_bare_key(k: &str) -> bool {
    !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `window.padding`, `font.features[2]`, `keybindings."cmd+d"`.
fn display_path(path: &[Seg]) -> String {
    let mut out = String::new();
    for seg in path {
        match seg {
            Seg::Key(k) => {
                if !out.is_empty() {
                    out.push('.');
                }
                if is_bare_key(k) {
                    out.push_str(k);
                } else {
                    out.push_str(&toml_string(k));
                }
            }
            Seg::Index(i) => out.push_str(&format!("[{i}]")),
        }
    }
    out
}

/// The dotted table path of the keys in `path` (no quoting, no indices),
/// as used by [`keys::keys_of`].
fn table_path(path: &[Seg]) -> String {
    path.iter()
        .filter_map(|s| match s {
            Seg::Key(k) => Some(k.as_str()),
            Seg::Index(_) => None,
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn error_path(path: &serde_path_to_error::Path) -> Vec<Seg> {
    use serde_path_to_error::Segment;
    path.iter()
        .filter_map(|s| match s {
            Segment::Seq { index } => Some(Seg::Index(*index)),
            Segment::Map { key } => Some(Seg::Key(key.clone())),
            Segment::Enum { variant } => Some(Seg::Key(variant.clone())),
            Segment::Unknown => None,
        })
        .collect()
}

fn ignored_path(path: &serde_ignored::Path<'_>) -> Vec<Seg> {
    use serde_ignored::Path as P;
    match path {
        P::Root => Vec::new(),
        P::Seq { parent, index } => {
            let mut out = ignored_path(parent);
            out.push(Seg::Index(*index));
            out
        }
        P::Map { parent, key } => {
            let mut out = ignored_path(parent);
            out.push(Seg::Key(key.clone()));
            out
        }
        P::Some { parent } | P::NewtypeStruct { parent } | P::NewtypeVariant { parent } => {
            ignored_path(parent)
        }
    }
}

/// The span of the value at `path` in the document, or of its key with
/// `key_span`. When the whole path does not exist, the span of its deepest
/// existing part.
fn locate(doc: &DeTable<'_>, path: &[Seg], key_span: bool) -> Option<Range<usize>> {
    let mut span = None;
    let mut cur: Option<&DeValue<'_>> = None;
    for (i, seg) in path.iter().enumerate() {
        let last = i + 1 == path.len();
        match seg {
            Seg::Key(k) => {
                let table = match cur {
                    None => doc,
                    Some(DeValue::Table(t)) => t,
                    Some(_) => break,
                };
                let Some((ks, vs)) = table.iter().find(|(ks, _)| ks.get_ref().as_ref() == k) else {
                    break;
                };
                span = Some(if last && key_span {
                    ks.span()
                } else {
                    vs.span()
                });
                cur = Some(vs.get_ref());
            }
            Seg::Index(n) => {
                let Some(DeValue::Array(items)) = cur else {
                    break;
                };
                let Some(item) = items.get(*n) else {
                    break;
                };
                span = Some(item.span());
                cur = Some(item.get_ref());
            }
        }
    }
    span
}

fn get_path<'t>(table: &'t Table, keys: &[&str]) -> Option<&'t Value> {
    let (first, rest) = keys.split_first()?;
    let mut value = table.get(*first)?;
    for k in rest {
        value = value.as_table()?.get(*k)?;
    }
    Some(value)
}

/// Remove the value at `keys`; whether it was there.
fn remove_path(table: &mut Table, keys: &[&str]) -> bool {
    let Some((last, parents)) = keys.split_last() else {
        return false;
    };
    let mut t = table;
    for p in parents {
        match t.get_mut(*p) {
            Some(Value::Table(inner)) => t = inner,
            _ => return false,
        }
    }
    t.remove(*last).is_some()
}

/// Deep-merge `user` into `base`: tables merge key by key, anything else
/// replaces.
pub(crate) fn merge(base: &mut Table, user: &Table) {
    for (k, v) in user {
        match (base.get_mut(k), v) {
            (Some(Value::Table(b)), Value::Table(u)) => merge(b, u),
            _ => {
                base.insert(k.clone(), v.clone());
            }
        }
    }
}

/// A TOML value as a short inline snippet for messages (`1`, `"Menlo"`,
/// `[]`, `{ x = 6, y = 4 }`), with floats shown at `f32` precision.
fn snippet(value: &Value) -> String {
    match value {
        Value::Float(f) => (*f as f32).to_string(),
        Value::String(s) => toml_string(s),
        Value::Array(items) => {
            let items: Vec<_> = items.iter().map(snippet).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Table(t) if t.is_empty() => "{}".to_owned(),
        Value::Table(t) => {
            let items: Vec<_> = t
                .iter()
                .map(|(k, v)| {
                    let k = if is_bare_key(k) {
                        k.clone()
                    } else {
                        toml_string(k)
                    };
                    format!("{k} = {}", snippet(v))
                })
                .collect();
            format!("{{ {} }}", items.join(", "))
        }
        other => other.to_string(),
    }
}

/// Make serde's messages speak TOML instead of Rust.
fn tidy_message(msg: &str) -> String {
    let mut out = msg
        .trim_end()
        .replace("expected i64", "expected an integer")
        .replace("expected f64", "expected a number")
        .replace("expected a sequence", "expected an array")
        .replace("expected a map", "expected a table")
        .replace("expected a borrowed string", "expected a string")
        .replace("floating point `", "float `");
    while let Some(start) = out.find("expected struct ") {
        let rest = &out[start + "expected struct ".len()..];
        let end = rest
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        let tail = rest[end..].to_owned();
        out.truncate(start);
        out.push_str("expected a table");
        out.push_str(&tail);
    }
    out
}

// ---------------------------------------------------------------- loader

struct Loader<'a> {
    src: &'a str,
    doc: &'a DeTable<'a>,
    /// The config file's directory, where `themes/` is.
    dir: Option<&'a Path>,
    diagnostics: Vec<Diagnostic>,
    /// The theme files named.
    theme_files: Vec<PathBuf>,
}

/// One keybinding entry: the combo and its action (`None` unbinds).
type Entry = (KeyCombo, Option<Action>);

impl Loader<'_> {
    fn report(
        &mut self,
        severity: Severity,
        path: &[Seg],
        span: Option<Range<usize>>,
        message: String,
    ) {
        self.diagnostics.push(Diagnostic {
            severity,
            key: display_path(path),
            message,
            location: span
                .as_ref()
                .map(|s| Location::of_offset(self.src, s.start)),
            span,
        });
    }

    /// An error about the value at `path`, which is ignored.
    fn invalid(&mut self, path: &[Seg], message: impl fmt::Display) {
        let span = locate(self.doc, path, false);
        self.report(
            Severity::Error,
            path,
            span,
            format!("{}: {message}", display_path(path)),
        );
    }

    fn load(&mut self, mut user: Table, platform: Platform) -> Config {
        let mut base = Config::default_for(platform);
        let themes = match user.remove("theme") {
            Some(value) => self.theme(&mut base, value),
            None => base.theme_colors.clone(),
        };
        // Applied over the colours of both themes below.
        let colors = user.remove("colors");
        let mut inherit = true;
        if let Some(value) = user.remove(INHERIT_KEY) {
            inherit = self.bool_or(&[key(INHERIT_KEY)], value, inherit);
        }
        let mut bindings = user.remove(keys::KEYBINDINGS);
        // `keybindings_inherit_defaults` written after the [keybindings]
        // header lands inside that table; honour it there too.
        if let Some(Value::Table(table)) = &mut bindings
            && let Some(value) = table.remove(INHERIT_KEY)
        {
            inherit = self.bool_or(&[key(keys::KEYBINDINGS), key(INHERIT_KEY)], value, inherit);
        }
        base.keybindings_inherit_defaults = inherit;

        let layouts = user.remove(keys::LAYOUTS);
        let mut config = self.deserialize(base, user);
        if let Some(value) = layouts {
            let read = self.layouts(value);
            config.layouts = read.layouts;
            config.invalid_layouts = read.left_out;
        }
        config.theme_colors = self.colors(themes, colors);
        config.set_system_appearance(Appearance::Dark);
        config.keybindings = self.keybindings(bindings, inherit, platform);
        expand_paths(&mut config, home_dir().as_deref());
        config
    }

    /// `[colors]` (`user`) applied over the colours of both themes. Its
    /// problems are reported once.
    fn colors(&mut self, themes: ThemeColors, user: Option<Value>) -> ThemeColors {
        /// The `[colors]` part of the schema.
        #[derive(Serialize, Deserialize)]
        struct Part {
            colors: Colors,
        }
        let Some(user) = user else {
            return themes;
        };
        let user = Table::from_iter([("colors".to_owned(), user)]);
        let same = themes.light == themes.dark;
        let dark = self
            .deserialize(
                Part {
                    colors: themes.dark,
                },
                user.clone(),
            )
            .colors;
        if same {
            return ThemeColors::both(dark);
        }
        let mut quiet = Loader {
            src: self.src,
            doc: self.doc,
            dir: self.dir,
            diagnostics: Vec::new(),
            theme_files: Vec::new(),
        };
        let light = quiet
            .deserialize(
                Part {
                    colors: themes.light,
                },
                user,
            )
            .colors;
        ThemeColors { light, dark }
    }

    /// `[layouts]`: each layout read on its own, the invalid ones
    /// reported and left out.
    fn layouts(&mut self, value: Value) -> layouts::ReadLayouts {
        let mut problems = Vec::new();
        let mut unknown = Vec::new();
        let mut read = |value: Value, at: &[Seg]| -> Option<RawLayout> {
            let mut on_ignored = |path: serde_ignored::Path<'_>| {
                let mut full = at.to_vec();
                full.extend(ignored_path(&path));
                unknown.push(full);
            };
            let de = serde_ignored::Deserializer::new(value, &mut on_ignored);
            match serde_path_to_error::deserialize::<_, RawLayout>(de) {
                Ok(raw) => Some(raw),
                Err(err) => {
                    let mut full = at.to_vec();
                    full.extend(error_path(err.path()));
                    let message = tidy_message(err.inner().message());
                    problems.push((full, format!("{message}; layout left out")));
                    None
                }
            }
        };
        let mut reported = Vec::new();
        let layouts = layouts::read_all(
            value,
            &mut |path, message| reported.push((path, message)),
            &mut read,
            home_dir().as_deref(),
        );
        for (path, message) in problems.into_iter().chain(reported) {
            self.invalid(&path, message);
        }
        for path in unknown {
            self.unknown_key(&path);
        }
        layouts
    }

    fn bool_or(&mut self, path: &[Seg], value: Value, default: bool) -> bool {
        match value {
            Value::Boolean(b) => b,
            other => {
                self.invalid(
                    path,
                    format_args!(
                        "expected true or false, found {}; using the default ({default})",
                        other.type_str()
                    ),
                );
                default
            }
        }
    }

    /// `theme = …`: sets `base.theme` and returns the themes' colours.
    fn theme(&mut self, base: &mut Config, value: Value) -> ThemeColors {
        let path = [key("theme")];
        match value {
            Value::String(name) => match self.theme_named(&path, &name, "the default themes") {
                Some((name, colors)) => {
                    base.theme = ThemeSetting::Single(name);
                    ThemeColors::both(colors)
                }
                None => base.theme_colors.clone(),
            },
            Value::Table(table) => {
                let mut mode = ThemeMode::System;
                let mut colors = ThemeColors::default();
                let mut light = theme::DEFAULT_LIGHT_THEME.to_owned();
                let mut dark = theme::DEFAULT_DARK_THEME.to_owned();
                for (k, v) in table {
                    let at = [key("theme"), key(&k)];
                    let slot = match k.as_str() {
                        "mode" => {
                            match v.as_str().and_then(ThemeMode::from_name) {
                                Some(m) => mode = m,
                                None => self.invalid(
                                    &at,
                                    format_args!(
                                        "expected \"system\", \"light\" or \"dark\", found {}; \
                                         using \"system\"",
                                        snippet(&v)
                                    ),
                                ),
                            }
                            continue;
                        }
                        "light" => (&mut light, &mut colors.light),
                        "dark" => (&mut dark, &mut colors.dark),
                        _ => {
                            self.unknown_key(&at);
                            continue;
                        }
                    };
                    let fallback = format!("`{}`", slot.0);
                    let Some(name) = v.as_str() else {
                        self.invalid(
                            &at,
                            format_args!(
                                "expected a theme name, found {}; using {fallback}",
                                v.type_str()
                            ),
                        );
                        continue;
                    };
                    if let Some((name, found)) = self.theme_named(&at, name, &fallback) {
                        *slot.0 = name;
                        *slot.1 = found;
                    }
                }
                base.theme = ThemeSetting::ByAppearance { mode, light, dark };
                colors
            }
            other => {
                self.invalid(
                    &path,
                    format_args!(
                        "expected a theme name or a table {{ mode, light, dark }}, found {}; \
                         using the default themes",
                        other.type_str()
                    ),
                );
                base.theme_colors.clone()
            }
        }
    }

    /// The theme `name` (at `path`): its display name and colours, or an
    /// error that `fallback` is used. Built-in themes come first, then
    /// theme files.
    fn theme_named(
        &mut self,
        path: &[Seg],
        name: &str,
        fallback: &str,
    ) -> Option<(String, Colors)> {
        if let Some((info, colors)) = theme::lookup(name) {
            return Some((info.name.to_owned(), colors));
        }
        let Some(file) = theme::file::resolve(name, self.dir) else {
            let themes_dir = self.dir.map(|dir| dir.join(theme::file::THEMES_DIR));
            if theme::is_dracula_pro(name) {
                let folder = themes_dir.map_or_else(
                    || "the themes folder next to the config file".to_owned(),
                    |dir| dir.display().to_string(),
                );
                self.invalid(
                    path,
                    format_args!(
                        "unknown theme `{name}`; using {fallback} (Dracula PRO is not built in: \
                         its licence forbids sharing it; put the kitty .conf theme files of your \
                         copy in {folder} and name one by its file name)"
                    ),
                );
                return None;
            }
            let names = theme::builtin_themes().iter().map(|t| t.name);
            let files = themes_dir.map(|dir| format!(", nor a file in {}", dir.display()));
            self.invalid(
                path,
                format_args!(
                    "unknown theme `{name}`{}; using {fallback} (not a built-in theme{}; the \
                     built-in themes are listed in docs/CONFIG.md)",
                    did_you_mean_ignoring_case(name, names),
                    files.unwrap_or_default(),
                ),
            );
            return None;
        };
        let loaded = theme::file::load_theme_file(&file);
        self.theme_files.push(file);
        match loaded {
            Ok(colors) => Some((name.to_owned(), colors)),
            Err(e) => {
                self.invalid(path, format_args!("{e}; using {fallback}"));
                None
            }
        }
    }

    /// Deserialize `user` merged over `base`. Each value serde rejects is
    /// reported, removed and the merge retried, so one bad value only
    /// costs its own default.
    fn deserialize<T: Serialize + DeserializeOwned>(&mut self, base: T, mut user: Table) -> T {
        let defaults = match Value::try_from(&base) {
            Ok(Value::Table(t)) => t,
            // Invariant: the defaults serialize (tested in `schema`).
            _ => return base,
        };
        for _ in 0..MAX_ATTEMPTS {
            let mut merged = defaults.clone();
            merge(&mut merged, &user);
            let mut ignored = Vec::new();
            let result = {
                let mut on_ignored =
                    |path: serde_ignored::Path<'_>| ignored.push(ignored_path(&path));
                let de = serde_ignored::Deserializer::new(Value::Table(merged), &mut on_ignored);
                serde_path_to_error::deserialize::<_, T>(de)
            };
            match result {
                Ok(config) => {
                    for path in ignored {
                        self.unknown_key(&path);
                    }
                    // `keybindings` is filled in by the caller.
                    return config;
                }
                Err(err) => {
                    let path = error_path(err.path());
                    let message = tidy_message(err.inner().message());
                    if !self.reject(&mut user, &defaults, &path, &message) {
                        break;
                    }
                }
            }
        }
        // Unreachable in practice: every rejection removes a user value.
        self.report(
            Severity::Error,
            &[],
            None,
            "could not apply the config file; using the defaults".to_owned(),
        );
        base
    }

    /// Report the invalid value at `path` and remove it from `user` (the
    /// enclosing array for array elements). Returns false if nothing could
    /// be removed.
    fn reject(&mut self, user: &mut Table, defaults: &Table, path: &[Seg], message: &str) -> bool {
        // Arrays are replaced as a whole: cut the path at the first index.
        let keys: Vec<&str> = path
            .iter()
            .map_while(|s| match s {
                Seg::Key(k) => Some(k.as_str()),
                Seg::Index(_) => None,
            })
            .collect();
        // Remove the deepest part of the path that the user wrote.
        let Some(len) = (1..=keys.len())
            .rev()
            .find(|&n| get_path(user, &keys[..n]).is_some())
        else {
            return false;
        };
        let removed = &keys[..len];
        remove_path(user, removed);

        let removed_path: Vec<Seg> = removed.iter().map(|k| key(k)).collect();
        let fallback = match get_path(defaults, removed) {
            _ if removed.len() == 1 => format!("using the defaults for [{}]", removed[0]),
            Some(default) if removed_path.len() == path.len() => {
                format!("using the default ({})", snippet(default))
            }
            Some(default) => format!(
                "using the default for {} ({})",
                display_path(&removed_path),
                snippet(default)
            ),
            None => "ignored".to_owned(),
        };
        let span = locate(self.doc, path, false);
        self.report(
            Severity::Error,
            path,
            span,
            format!("{}: {message}; {fallback}", display_path(path)),
        );
        true
    }

    fn unknown_key(&mut self, path: &[Seg]) {
        let Some((Seg::Key(name), parent)) = path.split_last() else {
            return;
        };
        let parent_path = table_path(parent);
        let siblings = keys::keys_of(&parent_path).unwrap_or_default();
        let mut hint = did_you_mean(name, siblings.iter().copied());
        if hint.is_empty() {
            // A key written under the wrong [section] header.
            let elsewhere: Vec<String> = keys::option_paths()
                .into_iter()
                .filter(|p| p.rsplit('.').next() == Some(name.as_str()))
                .collect();
            if let [only] = elsewhere.as_slice() {
                hint = format!(" (did you mean `{only}`?)");
            } else if !parent.is_empty()
                && keys::keys_of("").is_some_and(|top| top.contains(&name.as_str()))
            {
                // A top-level key (`theme`, a table of its own) written
                // after a [section] header belongs to that section.
                hint = format!(
                    " (`{name}` is a top-level key: put it above the first [section] header)"
                );
            }
        }
        let span = locate(self.doc, path, true);
        self.report(
            Severity::Warning,
            path,
            span,
            format!("unknown key `{}`, ignored{hint}", display_path(path)),
        );
    }

    // ------------------------------------------------------------ keybindings

    fn keybindings(
        &mut self,
        value: Option<Value>,
        inherit: bool,
        platform: Platform,
    ) -> Keybindings {
        let mut table = if inherit {
            Keybindings::defaults(platform)
        } else {
            Keybindings::empty()
        };
        let Some(value) = value else {
            return table;
        };
        let root = [key(keys::KEYBINDINGS)];
        let Value::Table(entries) = value else {
            self.invalid(
                &root,
                format_args!(
                    "expected a table of key combos, found {}; using the default keybindings",
                    value.type_str()
                ),
            );
            return table;
        };
        let mut common = Table::new();
        let mut per_platform = Vec::new();
        for (k, v) in entries {
            match (Platform::ALL.iter().find(|p| p.key() == k), v) {
                (Some(&p), Value::Table(t)) => per_platform.push((p, t)),
                (_, v) => {
                    common.insert(k, v);
                }
            }
        }
        for (combo, action) in self.binding_entries(&root, common) {
            apply(&mut table, combo, action);
        }
        per_platform.sort_by_key(|(p, _)| *p);
        for (p, entries) in per_platform {
            let path = [key(keys::KEYBINDINGS), key(p.key())];
            // The other platform's table is checked but not applied.
            let parsed = self.binding_entries(&path, entries);
            if p == platform {
                for (combo, action) in parsed {
                    apply(&mut table, combo, action);
                }
            }
        }
        table
    }

    /// Parse the entries of one keybinding table, in file order.
    fn binding_entries(&mut self, prefix: &[Seg], entries: Table) -> Vec<Entry> {
        let mut entries: Vec<(String, Value, Option<Range<usize>>)> = entries
            .into_iter()
            .map(|(k, v)| {
                let mut path = prefix.to_vec();
                path.push(Seg::Key(k.clone()));
                let span = locate(self.doc, &path, true);
                (k, v, span)
            })
            .collect();
        entries.sort_by_key(|(_, _, span)| span.as_ref().map_or(usize::MAX, |s| s.start));

        let mut out: Vec<Entry> = Vec::new();
        let mut seen: Vec<(KeyCombo, String)> = Vec::new();
        for (name, value, key_span) in entries {
            let mut path = prefix.to_vec();
            path.push(Seg::Key(name.clone()));
            let combo = match name.parse::<KeyCombo>() {
                Ok(combo) => combo,
                Err(e) => {
                    self.report(
                        Severity::Error,
                        &path,
                        key_span,
                        format!("{}; binding ignored", combo_error(&name, &e)),
                    );
                    continue;
                }
            };
            let action = match value {
                Value::String(s) if s == "none" => None,
                value => match Action::deserialize(value) {
                    Ok(action) => Some(action),
                    Err(e) => {
                        self.invalid(
                            &path,
                            format_args!("{}; binding ignored", tidy_message(e.message())),
                        );
                        continue;
                    }
                },
            };
            if let Some((_, first)) = seen.iter().find(|(c, _)| *c == combo) {
                self.report(
                    Severity::Warning,
                    &path,
                    key_span,
                    format!("`{name}` is the same key combo as `{first}`, which it replaces"),
                );
            } else {
                seen.push((combo, name));
            }
            out.push((combo, action));
        }
        out
    }
}

fn combo_error(name: &str, e: &KeyComboError) -> String {
    match e {
        KeyComboError::Empty => format!("invalid key combo `{name}`: empty part"),
        KeyComboError::UnknownKey(k) => format!("invalid key combo `{name}`: unknown key `{k}`"),
        KeyComboError::Invalid(_) => format!(
            "invalid key combo `{name}`: expected modifiers (ctrl, alt, shift, cmd or super) \
             joined by `+`, each at most once, then one key"
        ),
        KeyComboError::UnsupportedModifier(m) => format!(
            "invalid key combo `{name}`: no keyboard reports `{m}` to meltty, so the binding \
             could never fire (the modifiers are ctrl, alt, shift and cmd or super)"
        ),
    }
}

fn apply(table: &mut Keybindings, combo: KeyCombo, action: Option<Action>) {
    match action {
        Some(action) => table.bind(combo, action),
        None => table.unbind(combo),
    }
}

/// Expand a leading `~` in the options that hold paths.
fn expand_paths(config: &mut Config, home: Option<&Path>) {
    let terminal = &mut config.terminal;
    if let Some(shell) = &terminal.shell {
        let expanded = expand_tilde(Path::new(shell), home);
        if let Ok(s) = expanded.into_os_string().into_string() {
            terminal.shell = Some(s);
        }
    }
    if let Some(dir) = &terminal.working_directory {
        terminal.working_directory = Some(expand_tilde(dir, home));
    }
}

#[cfg(test)]
mod tests {
    use meltty_input::{Key, KeyEvent, Modifiers, NamedKey};

    use super::*;
    use crate::color::Rgb;
    use crate::schema::{CursorStyle, Decorations, Padding};

    fn ok(src: &str) -> LoadedConfig {
        parse_for(src, Platform::Linux).unwrap()
    }

    fn mac(src: &str) -> LoadedConfig {
        parse_for(src, Platform::MacOs).unwrap()
    }

    fn messages(loaded: &LoadedConfig) -> Vec<String> {
        loaded.diagnostics.iter().map(ToString::to_string).collect()
    }

    fn combo(s: &str) -> KeyCombo {
        s.parse().unwrap()
    }

    fn bound(loaded: &LoadedConfig, s: &str) -> Option<Action> {
        loaded
            .config
            .keybindings
            .get(&combo(s))
            .map(|b| b.action.clone())
    }

    #[test]
    fn empty_file_gives_the_defaults() {
        for platform in Platform::ALL {
            let loaded = parse_for("", platform).unwrap();
            assert_eq!(loaded, LoadedConfig::defaults(platform));
            let comments = parse_for("# nothing here\n\n", platform).unwrap();
            assert_eq!(comments, LoadedConfig::defaults(platform));
        }
    }

    #[test]
    fn partial_config_changes_only_what_it_sets() {
        let loaded = ok("[font]\nsize = 14\n\n[window]\npadding = 0\n");
        assert!(loaded.diagnostics.is_empty(), "{:?}", messages(&loaded));
        let mut want = Config::default_for(Platform::Linux);
        want.font.size = 14.0;
        want.window.padding = Padding { x: 0.0, y: 0.0 };
        assert_eq!(loaded.config, want);
    }

    #[test]
    fn dotted_and_inline_tables_work() {
        let loaded = ok("window.opacity = 0.9\ncursor = { style = \"bar\" }\n");
        assert!(loaded.diagnostics.is_empty());
        assert_eq!(loaded.config.window.opacity, 0.9);
        assert_eq!(loaded.config.cursor.style, CursorStyle::Bar);
        assert!(!loaded.config.cursor.blink);
    }

    #[test]
    fn hotkeys_need_a_modifier() {
        assert_eq!(ok("hotkey = \"ctrl+grave\"\n").config.hotkey, "ctrl+grave");
        assert_eq!(ok("hotkey = \"f12\"\n").config.hotkey, "f12");
        assert_eq!(ok("hotkey = \"\"\n").config.hotkey, "");
        for bad in ["a", "ctrl+nope", "ctrl+"] {
            let loaded = ok(&format!("hotkey = \"{bad}\"\n"));
            assert_eq!(loaded.config.hotkey, "", "{bad}");
            assert!(loaded.has_errors(), "{bad}");
        }
    }

    #[test]
    fn triggers_are_tables_with_defaults() {
        use crate::schema::TriggerAction;
        let loaded = ok(concat!(
            "[[triggers]]\nregex = 'error'\n",
            "[[triggers]]\nregex = 'done'\naction = \"notify\"\ncolor = \"#102030\"\n",
        ));
        assert_eq!(loaded.diagnostics, []);
        let [a, b] = loaded.config.triggers.as_slice() else {
            panic!("{:?}", loaded.config.triggers)
        };
        assert_eq!(
            (a.regex.as_str(), a.action, a.color),
            ("error", TriggerAction::Highlight, None)
        );
        assert_eq!(b.action, TriggerAction::Notify);
        assert_eq!(b.color, Some(crate::Rgb::new(0x10, 0x20, 0x30)));
    }

    #[test]
    fn an_invalid_trigger_regex_drops_the_triggers() {
        let loaded = ok("[[triggers]]\nregex = 'ok'\n[[triggers]]\nregex = '(open'\n");
        assert!(loaded.config.triggers.is_empty());
        let [d] = loaded.diagnostics.as_slice() else {
            panic!("{:?}", loaded.diagnostics)
        };
        assert!(d.to_string().contains("invalid regex \"(open\""), "{d}");
        let many = "[[triggers]]\nregex = 'x'\n".repeat(crate::schema::MAX_TRIGGERS + 1);
        assert!(ok(&many).config.triggers.is_empty());
        let long = format!("triggers = [{{ regex = '{}' }}]\n", "a".repeat(2000));
        assert!(ok(&long).has_errors());
    }

    #[test]
    fn context_menu_actions_are_tables_with_defaults() {
        use crate::schema::{ContextOn, RunIn};
        let loaded = ok(concat!(
            "[context_menu]\nsearch_url = \"https://duckduckgo.com/?q={query}\"\n",
            "[[context_menu.actions]]\ntitle = \"Blame\"\non = \"file\"\n",
            "run = [\"tig\", \"blame\", \"+{line}\", \"{path}\"]\nin = \"split\"\n",
            "[[context_menu.actions]]\ntitle = \"Say\"\non = \"selection\"\n",
            "run = [\"say\", \"{selection}\", \"{}\"]\n",
        ));
        assert_eq!(loaded.diagnostics, []);
        let menu = &loaded.config.context_menu;
        assert_eq!(menu.search_url, "https://duckduckgo.com/?q={query}");
        let [blame, say] = menu.actions.as_slice() else {
            panic!("{:?}", menu.actions)
        };
        assert_eq!(
            (blame.title.as_str(), blame.on, blame.run_in),
            ("Blame", ContextOn::File, RunIn::Split)
        );
        assert_eq!(blame.run, ["tig", "blame", "+{line}", "{path}"]);
        assert_eq!(
            (say.on, say.run_in),
            (ContextOn::Selection, RunIn::Background)
        );
    }

    #[test]
    fn invalid_context_menu_actions_are_dropped() {
        let bad = [
            ("title = \"\"\non = \"file\"\nrun = [\"x\"]", "title"),
            ("title = \"A\"\non = \"file\"\nrun = []", "`run` needs"),
            (
                "title = \"A\"\non = \"file\"\nrun = [\"x\", \"{pth}\"]",
                "{pth}",
            ),
            ("title = \"A\"\non = \"elsewhere\"\nrun = [\"x\"]", "on"),
            (
                "title = \"A\"\non = \"file\"\nrun = [\"x\"]\nin = \"window\"",
                "in",
            ),
        ];
        for (table, says) in bad {
            let loaded = ok(&format!("[[context_menu.actions]]\n{table}\n"));
            assert!(loaded.config.context_menu.actions.is_empty(), "{table}");
            assert!(loaded.has_errors(), "{table}");
            let text = messages(&loaded).join("\n");
            assert!(text.contains(says), "{table}: {text}");
        }
        let many = "[[context_menu.actions]]\ntitle = \"A\"\non = \"always\"\nrun = [\"x\"]\n"
            .repeat(crate::schema::MAX_CONTEXT_ACTIONS + 1);
        assert!(ok(&many).config.context_menu.actions.is_empty());
        for url in ["ftp://x/{query}", "https://x/?q=", "https://x/ {query}"] {
            let loaded = ok(&format!("[context_menu]\nsearch_url = \"{url}\"\n"));
            assert!(loaded.has_errors(), "{url}");
            assert_eq!(
                loaded.config.context_menu.search_url,
                crate::schema::DEFAULT_SEARCH_URL
            );
        }
    }

    #[test]
    fn a_bad_layout_is_left_out_alone() {
        let loaded = ok(concat!(
            "[layouts.dev]\ncwd = \"/src\"\n",
            "[[layouts.dev.tabs]]\nsplit = \"down\"\npanes = [{ command = [\"vim\"] }, {}]\n",
            "[layouts.bad]\ntabs = [{ split = \"sideways\", panes = [{}, {}] }]\n",
            "[layouts.typed]\ntabs = [{ command = \"vim\" }]\n",
            "[layouts.odd]\ntabs = [{ comand = [\"x\"] }]\n",
        ));
        let names: Vec<&str> = loaded.config.layouts.keys().map(String::as_str).collect();
        assert_eq!(names, ["dev", "odd"]);
        assert_eq!(loaded.config.invalid_layouts, ["bad", "typed"]);
        let dev = &loaded.config.layouts["dev"];
        let panes: Vec<_> = dev.panes().collect();
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[1].cwd.as_deref(), Some(Path::new("/src")));
        let text = messages(&loaded).join("\n");
        assert!(
            text.contains("line 7, column 19: layouts.bad.tabs[0].split: unknown split"),
            "{text}"
        );
        assert!(text.contains("layouts.typed.tabs[0].command"), "{text}");
        assert!(
            text.contains("unknown key `layouts.odd.tabs[0].comand`"),
            "{text}"
        );
        assert_eq!(loaded.diagnostics.len(), 3, "{text}");

        let loaded = ok("layouts = 3\n");
        assert!(loaded.config.layouts.is_empty() && loaded.has_errors());
        let loaded = ok("[layouts.\" x\"]\ntabs = [{}]\n");
        assert!(loaded.config.layouts.is_empty() && loaded.has_errors());
        assert_eq!(loaded.config.invalid_layouts, [" x"]);
        assert!(ok("layouts = {}\n").diagnostics.is_empty());
    }

    #[test]
    fn quick_select_alphabet_and_patterns() {
        let loaded = ok(concat!(
            "[quick_select]\nalphabet = \"asdfjkl\"\n",
            "patterns = ['[A-Z]+-\\d+', 'sha256:([0-9a-f]{64})']\n",
        ));
        assert_eq!(loaded.diagnostics, []);
        let qs = &loaded.config.quick_select;
        assert_eq!(qs.alphabet, "asdfjkl");
        let compiled = qs.compile_patterns();
        assert_eq!(compiled.len(), 2);
        assert!(compiled[0].is_match("MEL-12"));
        let defaults = crate::schema::QuickSelectConfig::default();
        for alphabet in ["a", "aa", "asdA", "as df", "äsdf", ""] {
            let loaded = ok(&format!("[quick_select]\nalphabet = \"{alphabet}\"\n"));
            assert!(loaded.has_errors(), "{alphabet}");
            assert_eq!(loaded.config.quick_select.alphabet, defaults.alphabet);
        }
        let loaded = ok("[quick_select]\npatterns = ['(open', 'fine']\n");
        assert!(loaded.config.quick_select.patterns.is_empty());
        let text = messages(&loaded).join("\n");
        assert!(text.contains("invalid regex \"(open\""), "{text}");
        let many = format!(
            "[quick_select]\npatterns = [{}]\n",
            vec!["'x'"; crate::schema::MAX_QUICK_SELECT_PATTERNS + 1].join(", ")
        );
        assert!(ok(&many).has_errors());
        let long = format!("[quick_select]\npatterns = ['{}']\n", "a".repeat(2000));
        assert!(ok(&long).has_errors());
    }

    #[test]
    fn scrollback_pager_needs_a_program() {
        let default = crate::Config::default().terminal.scrollback_pager;
        assert_eq!(default, ["less", "-R", "+G"]);
        let loaded = ok("[terminal]\nscrollback_pager = [\"nvim\", \"+\", \"{file}\"]\n");
        assert_eq!(loaded.diagnostics, []);
        assert_eq!(
            loaded.config.terminal.scrollback_pager,
            ["nvim", "+", "{file}"]
        );
        let many = format!(
            "[terminal]\nscrollback_pager = [{}]\n",
            vec!["'x'"; crate::schema::MAX_PAGER_ARGS + 1].join(", ")
        );
        let long = format!(
            "[terminal]\nscrollback_pager = ['less', '{}']\n",
            "a".repeat(5000)
        );
        for bad in [
            "[terminal]\nscrollback_pager = []\n".to_owned(),
            "[terminal]\nscrollback_pager = [\" \", \"x\"]\n".to_owned(),
            "[terminal]\nscrollback_pager = [\"less\", \"a\\u0000b\"]\n".to_owned(),
            many,
            long,
        ] {
            let loaded = ok(&bad);
            assert!(loaded.has_errors(), "{bad}");
            assert_eq!(loaded.config.terminal.scrollback_pager, default);
        }
    }

    #[test]
    fn links_editor_is_a_command_or_unset() {
        let default = crate::Config::default().links.editor;
        assert!(default.is_empty());
        let loaded = ok("[links]\neditor = [\"code\", \"-g\", \"{file}:{line}\"]\n");
        assert_eq!(loaded.diagnostics, []);
        assert_eq!(loaded.config.links.editor, ["code", "-g", "{file}:{line}"]);
        assert_eq!(ok("[links]\neditor = []\n").diagnostics, []);
        for bad in [
            "[links]\neditor = [\" \", \"x\"]\n",
            "[links]\neditor = [\"vi\", \"a\\u0000b\"]\n",
        ] {
            let loaded = ok(bad);
            assert!(loaded.has_errors(), "{bad}");
            assert_eq!(loaded.config.links.editor, default);
        }
    }

    #[test]
    fn placeholders_are_lowercase_words_in_braces() {
        use crate::schema::placeholders;
        let found: Vec<_> = placeholders("+{line}:{column} {} { x } {Path} {a").collect();
        assert_eq!(found, ["line", "column"]);
    }

    #[test]
    fn invalid_value_falls_back_alone_and_is_located() {
        let loaded = ok("[window]\ncolumns = 120\nopacity = 1.5\ndecorations = \"none\"\n");
        assert_eq!(loaded.config.window.opacity, 1.0);
        assert_eq!(loaded.config.window.columns, 120);
        assert_eq!(loaded.config.window.decorations, Decorations::None);
        let [d] = loaded.diagnostics.as_slice() else {
            panic!("{:?}", loaded.diagnostics)
        };
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.key, "window.opacity");
        assert_eq!(
            d.location,
            Some(Location {
                line: 3,
                column: 11
            })
        );
        assert_eq!(
            d.to_string(),
            "line 3, column 11: window.opacity: 1.5 is out of range, expected 0 to 1; \
             using the default (1)"
        );
        assert!(loaded.has_errors());
    }

    #[test]
    fn several_invalid_values_are_all_reported_in_file_order() {
        let loaded = ok(concat!(
            "[cursor]\nstyle = \"beam\"\n",
            "[font]\nsize = \"big\"\nfamily = \"Iosevka\"\n",
            "[terminal]\nscrollback_lines = -1\n",
        ));
        assert_eq!(loaded.config.font.family, "Iosevka");
        assert_eq!(loaded.config.font.size, 11.0);
        assert_eq!(loaded.config.cursor.style, CursorStyle::Block);
        assert_eq!(loaded.config.terminal.scrollback_lines, 10_000);
        let keys: Vec<_> = loaded.diagnostics.iter().map(|d| d.key.as_str()).collect();
        assert_eq!(
            keys,
            ["cursor.style", "font.size", "terminal.scrollback_lines"]
        );
        let m = messages(&loaded);
        assert!(
            m[0].contains("unknown variant `beam`, expected one of `block`, `bar`, `underline`"),
            "{}",
            m[0]
        );
        assert!(m[1].contains("expected a number"), "{}", m[1]);
        assert!(m[2].contains("-1 is out of range"), "{}", m[2]);
    }

    #[test]
    fn wrong_type_for_a_section_resets_that_section() {
        let loaded = ok("font = \"Menlo\"\n[cursor]\nblink = true\n");
        assert_eq!(
            loaded.config.font,
            Config::default_for(Platform::Linux).font
        );
        assert!(loaded.config.cursor.blink);
        let [d] = loaded.diagnostics.as_slice() else {
            panic!()
        };
        assert_eq!(
            d.message,
            "font: invalid type: string \"Menlo\", expected a table; using the defaults for [font]"
        );
        assert_eq!(d.location, Some(Location { line: 1, column: 8 }));
    }

    #[test]
    fn invalid_array_element_rejects_the_array() {
        let loaded = ok("[font]\nfeatures = [\"+ss01\", \"bogus\"]\nfallback = [\"Noto\"]\n");
        assert!(loaded.config.font.features.is_empty());
        assert_eq!(loaded.config.font.fallback, ["Noto"]);
        let [d] = loaded.diagnostics.as_slice() else {
            panic!()
        };
        assert_eq!(d.key, "font.features[1]");
        assert_eq!(
            d.location,
            Some(Location {
                line: 2,
                column: 22
            })
        );
        assert!(
            d.message
                .ends_with("using the default for font.features ([])"),
            "{}",
            d.message
        );
    }

    #[test]
    fn invalid_map_entry_is_dropped_alone() {
        let loaded = ok(concat!(
            "[colors.indexed]\n",
            "17 = \"#ffffff\"\n",
            "300 = \"#000000\"\n",
            "20 = \"pink\"\n",
            "[terminal.env]\n",
            "EDITOR = \"vim\"\n",
            "\"A=B\" = \"x\"\n",
        ));
        let c = &loaded.config;
        assert_eq!(c.colors.indexed.len(), 1);
        assert_eq!(c.colors.indexed[&17], Rgb::new(255, 255, 255));
        assert_eq!(c.terminal.env.len(), 1);
        assert_eq!(c.terminal.env["EDITOR"], "vim");
        let keys: Vec<_> = loaded.diagnostics.iter().map(|d| d.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "colors.indexed.300",
                "colors.indexed.20",
                "terminal.env.\"A=B\""
            ]
        );
        assert!(messages(&loaded)[0].contains("invalid palette index `300`"));
        assert!(messages(&loaded)[1].contains("invalid colour `pink`"));
        assert!(loaded.diagnostics[0].message.ends_with("; ignored"));
    }

    #[test]
    fn padding_tables_merge_and_report_errors() {
        // A partial table keeps the default for the other side.
        let loaded = ok("[window]\npadding = { x = 2 }\n");
        assert!(loaded.diagnostics.is_empty());
        assert_eq!(loaded.config.window.padding, Padding { x: 2.0, y: 4.0 });

        let loaded = ok("[window]\npadding = { x = 2, y = -3 }\n");
        assert_eq!(loaded.config.window.padding, Padding { x: 6.0, y: 4.0 });
        let m = &messages(&loaded)[0];
        assert!(m.contains("padding -3 out of range"), "{m}");
        assert!(m.ends_with("using the default ({ x = 6, y = 4 })"), "{m}");

        let loaded = ok("[window]\npadding = { x = 2, z = 1 }\n");
        assert_eq!(loaded.config.window.padding, Padding { x: 2.0, y: 4.0 });
        assert_eq!(
            messages(&loaded),
            ["line 2, column 20: unknown key `window.padding.z`, ignored (did you mean `x`?)"]
        );
    }

    #[test]
    fn unknown_keys_warn_with_suggestions() {
        let loaded = ok(concat!(
            "opacity = 0.5\n",
            "[font]\nsise = 20\nsize = 12\n",
            "[windw]\nblur = true\n",
            "[colors.normal]\nred = \"#ff0000\"\npurple = \"#800080\"\n",
        ));
        assert_eq!(loaded.config.font.size, 12.0);
        assert_eq!(loaded.config.colors.normal.red, Rgb::new(255, 0, 0));
        assert!(!loaded.has_errors());
        let m = messages(&loaded);
        assert_eq!(
            m,
            [
                "line 1, column 1: unknown key `opacity`, ignored (did you mean `window.opacity`?)",
                "line 3, column 1: unknown key `font.sise`, ignored (did you mean `size`?)",
                "line 5, column 2: unknown key `windw`, ignored (did you mean `window`?)",
                "line 9, column 1: unknown key `colors.normal.purple`, ignored",
            ]
        );
        assert!(
            loaded
                .diagnostics
                .iter()
                .all(|d| d.severity == Severity::Warning)
        );
    }

    #[test]
    fn a_top_level_key_after_a_section_header_says_where_it_goes() {
        let loaded =
            parse("[mouse]\ntheme = \"Nord\"\nkeybindings_inherit_defaults = false\n").unwrap();
        let m: Vec<String> = loaded.diagnostics.iter().map(|d| d.to_string()).collect();
        assert!(
            m[0].contains("unknown key `mouse.theme`, ignored (`theme` is a top-level key"),
            "{m:?}"
        );
        assert!(
            m[1].contains("did you mean `keybindings_inherit_defaults`"),
            "{m:?}"
        );
    }

    #[test]
    fn syntax_error_fails_with_a_location() {
        let err = parse_for("[font]\nsize = = 3\n", Platform::Linux).unwrap_err();
        let ConfigError::Syntax { path, diagnostic } = &err else {
            panic!("{err}")
        };
        assert_eq!(path, &None);
        assert_eq!(diagnostic.location.map(|l| l.line), Some(2));
        assert!(diagnostic.message.starts_with("invalid TOML: "));
        assert!(err.to_string().starts_with("line 2, column "), "{err}");

        let dup = parse_for("a = 1\na = 2\n", Platform::Linux).unwrap_err();
        assert!(matches!(dup, ConfigError::Syntax { .. }));
    }

    #[test]
    fn theme_selects_colours_and_colors_override_it() {
        let loaded = ok("theme = \"dracula\"\n[colors]\nbackground = \"#000\"\n");
        let dracula = theme::builtin_theme("Dracula").unwrap();
        assert_eq!(loaded.config.theme, ThemeSetting::Single("Dracula".into()));
        assert_eq!(loaded.config.colors.background, Rgb::new(0, 0, 0));
        assert_eq!(loaded.config.colors.normal, dracula.normal);
        assert_eq!(loaded.config.colors.foreground, dracula.foreground);
        // One theme: the same colours in both appearances.
        let mut config = loaded.config.clone();
        config.set_system_appearance(Appearance::Light);
        assert_eq!(config.colors, loaded.config.colors);
    }

    #[test]
    fn a_light_and_a_dark_theme_follow_the_system() {
        let loaded = ok("theme = { light = \"solarized-light\", dark = \"Nord\" }\n\
                         [colors]\nbackground = \"#000\"\n");
        assert!(loaded.diagnostics.is_empty(), "{:?}", messages(&loaded));
        let mut config = loaded.config;
        assert_eq!(
            config.theme,
            ThemeSetting::ByAppearance {
                mode: ThemeMode::System,
                light: "Solarized Light".into(),
                dark: "Nord".into(),
            }
        );
        let solarized = theme::builtin_theme("Solarized Light").unwrap();
        let nord = theme::builtin_theme("Nord").unwrap();
        // Dark until told otherwise.
        assert_eq!(config.colors.foreground, nord.foreground);
        config.set_system_appearance(Appearance::Light);
        assert_eq!(config.colors.foreground, solarized.foreground);
        assert_eq!(config.colors.normal, solarized.normal);
        // [colors] applies to both.
        assert_eq!(config.colors.background, Rgb::new(0, 0, 0));
        config.set_system_appearance(Appearance::Dark);
        assert_eq!(config.colors.background, Rgb::new(0, 0, 0));
        assert_eq!(config.colors.normal, nord.normal);
    }

    #[test]
    fn a_fixed_mode_ignores_the_system() {
        let loaded = ok("theme = { mode = \"light\", dark = \"Nord\" }\n");
        let mut config = loaded.config;
        let light = theme::builtin_theme(theme::DEFAULT_LIGHT_THEME).unwrap();
        assert_eq!(config.colors, light);
        config.set_system_appearance(Appearance::Dark);
        assert_eq!(config.colors, light);
        let dark = ok("theme = { mode = \"dark\", light = \"Nord\" }\n").config;
        assert_eq!(dark.colors, Config::default_for(Platform::Linux).colors);
    }

    #[test]
    fn bad_theme_tables_fall_back_per_entry() {
        let loaded = ok("theme = { mode = \"dusk\", light = \"nope\", dark = 7, tone = 1 }\n");
        assert_eq!(loaded.config.theme, ThemeSetting::default());
        assert_eq!(loaded.config.theme_colors, ThemeColors::default());
        let m = messages(&loaded);
        assert_eq!(m.len(), 4, "{m:?}");
        assert!(m[0].contains("theme.mode: expected \"system\", \"light\" or \"dark\", found \"dusk\"; using \"system\""), "{}", m[0]);
        assert!(
            m[1].contains("theme.light: unknown theme `nope`; using `meltty Light`"),
            "{}",
            m[1]
        );
        assert!(
            m[2].contains("theme.dark: expected a theme name, found integer; using `meltty Dark`"),
            "{}",
            m[2]
        );
        assert!(m[3].contains("unknown key `theme.tone`"), "{}", m[3]);
        let good_dark = ok("theme = { light = \"nope\", dark = \"Nord\" }\n");
        assert_eq!(
            good_dark.config.theme_colors.dark,
            theme::builtin_theme("Nord").unwrap()
        );
    }

    /// A kitty theme file: Nord's colours under another name.
    fn nord_as_kitty() -> String {
        let nord = theme::builtin_theme("Nord").unwrap();
        let mut text = format!(
            "foreground {}\nbackground {}\n",
            nord.foreground, nord.background
        );
        let ansi = nord
            .normal
            .to_array()
            .into_iter()
            .chain(nord.bright.to_array());
        for (i, c) in ansi.enumerate() {
            text.push_str(&format!("color{i} {c}\n"));
        }
        text
    }

    #[test]
    fn themes_from_files() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        std::fs::create_dir(&themes).unwrap();
        std::fs::write(themes.join("Arctic Pro.conf"), nord_as_kitty()).unwrap();
        std::fs::write(themes.join("broken.conf"), "foreground #fff\n").unwrap();
        let config = dir.path().join("meltty.toml");
        let nord = theme::builtin_theme("Nord").unwrap();
        let load = |src: &str| {
            std::fs::write(&config, src).unwrap();
            load_for(&config, Platform::Linux).unwrap()
        };

        // By name from themes/, by a path relative to the config file.
        for name in ["arctic-pro", "themes/Arctic Pro.conf"] {
            let loaded = load(&format!("theme = \"{name}\"\n"));
            assert!(loaded.diagnostics.is_empty(), "{:?}", messages(&loaded));
            assert_eq!(loaded.config.theme, ThemeSetting::Single(name.into()));
            assert_eq!(loaded.config.colors.normal, nord.normal);
            assert_eq!(loaded.config.colors.background, nord.background);
        }
        // In a light/dark pair.
        let loaded = load("theme = { mode = \"dark\", dark = \"Arctic Pro\" }\n");
        assert_eq!(loaded.config.colors.bright, nord.bright);

        let loaded = load("theme = \"broken\"\n");
        let m = &messages(&loaded)[0];
        assert!(m.contains("broken.conf: missing background, color0"), "{m}");
        assert!(m.ends_with("; using the default themes"), "{m}");
        assert_eq!(loaded.config.theme, ThemeSetting::default());

        let loaded = load("theme = { light = \"gone.toml\" }\n");
        let m = &messages(&loaded)[0];
        assert!(m.contains("theme.light: cannot read"), "{m}");
        assert!(m.ends_with("; using `meltty Light`"), "{m}");

        let loaded = load("theme = \"Arctic\"\n");
        let m = &messages(&loaded)[0];
        assert!(m.contains("nor a file in"), "{m}");

        // Without a config file there is no themes/ directory.
        assert!(ok("theme = \"arctic-pro\"\n").has_errors());
    }

    #[test]
    fn colour_problems_are_reported_once() {
        let loaded = ok("theme = { light = \"Solarized Light\", dark = \"Nord\" }\n\
                         [colors]\nbackground = \"blue\"\nshade = 1\n");
        let m = messages(&loaded);
        assert_eq!(m.len(), 2, "{m:?}");
        let nord = theme::builtin_theme("Nord").unwrap();
        let solarized = theme::builtin_theme("Solarized Light").unwrap();
        assert_eq!(loaded.config.theme_colors.dark.background, nord.background);
        assert_eq!(
            loaded.config.theme_colors.light.background,
            solarized.background
        );
    }

    #[test]
    fn unknown_theme_uses_the_default_one() {
        let loaded = ok("theme = \"drakula\"\n");
        assert_eq!(loaded.config.theme, ThemeSetting::default());
        assert_eq!(
            loaded.config.colors,
            Config::default_for(Platform::Linux).colors
        );
        let m = &messages(&loaded)[0];
        assert!(
            m.starts_with(
                "line 1, column 9: theme: unknown theme `drakula` (did you mean `Dracula`?); \
                 using the default themes"
            ),
            "{m}"
        );
        assert!(ok("theme = 3\n").has_errors());
    }

    #[test]
    fn dracula_pro_says_where_a_bought_copy_goes() {
        for name in [
            "Dracula Pro",
            "dracula-pro",
            "Dracula PRO Blade",
            "DraculaPro",
        ] {
            let loaded = ok(&format!("theme = \"{name}\"\n"));
            assert_eq!(loaded.config.theme, ThemeSetting::default());
            let m = &messages(&loaded)[0];
            assert!(m.contains(&format!("unknown theme `{name}`")), "{m}");
            assert!(m.contains("Dracula PRO is not built in"), "{m}");
            assert!(m.contains("kitty .conf"), "{m}");
            assert!(!m.contains("did you mean"), "{m}");
        }
        // Found in the themes directory, it is just a theme file.
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join(theme::file::THEMES_DIR);
        std::fs::create_dir(&themes).unwrap();
        let mut kitty = String::from("foreground #F8F8F2\nbackground #22212C\n");
        for i in 0..16 {
            kitty.push_str(&format!("color{i} #{:06X}\n", 0x0f0f0f * (i + 1)));
        }
        std::fs::write(themes.join("dracula-pro.conf"), kitty).unwrap();
        let path = dir.path().join("meltty.toml");
        let loaded = parse_at("theme = \"Dracula Pro\"\n", Platform::Linux, &path).unwrap();
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(loaded.config.colors.background, Rgb::new(0x22, 0x21, 0x2c));
        // A folder named in the message when there is one.
        let loaded = parse_at("theme = \"Dracula Pro Blade\"\n", Platform::Linux, &path).unwrap();
        let m = loaded.diagnostics[0].message.clone();
        assert!(m.contains(&themes.display().to_string()), "{m}");
    }

    #[test]
    fn colours_accept_short_hex() {
        let loaded = ok("[colors]\nforeground = \"#abc\"\n[colors.bright]\nblue = \"#0000FF\"\n");
        assert_eq!(loaded.config.colors.foreground, Rgb::new(0xaa, 0xbb, 0xcc));
        assert_eq!(loaded.config.colors.bright.blue, Rgb::new(0, 0, 255));
        assert!(loaded.diagnostics.is_empty());
    }

    #[test]
    fn url_modifier_and_option_as_alt() {
        let loaded =
            mac("[mouse]\nurl_modifier = \"cmd+shift\"\n[macos]\noption_as_alt = \"left\"\n");
        assert_eq!(
            loaded.config.mouse.url_modifier,
            Modifiers::SUPER | Modifiers::SHIFT
        );
        assert!(loaded.config.macos.option_as_alt.left());
        let bad = ok("[mouse]\nurl_modifier = \"ctrl+q\"\n");
        assert_eq!(bad.config.mouse.url_modifier, Modifiers::CTRL);
        assert!(bad.has_errors());
    }

    #[test]
    fn paths_expand_a_leading_tilde() {
        let mut config = Config::default_for(Platform::Linux);
        config.terminal.shell = Some("~/bin/fish".into());
        config.terminal.working_directory = Some("~/src".into());
        expand_paths(&mut config, Some(Path::new("/home/me")));
        assert_eq!(config.terminal.shell.as_deref(), Some("/home/me/bin/fish"));
        assert_eq!(
            config.terminal.working_directory.as_deref(),
            Some(Path::new("/home/me/src"))
        );
        let loaded = ok("[terminal]\nshell = \"/bin/zsh\"\nshell_args = [\"-l\"]\n");
        assert_eq!(loaded.config.terminal.shell.as_deref(), Some("/bin/zsh"));
        assert_eq!(loaded.config.terminal.shell_args, ["-l"]);
    }

    #[test]
    fn keybindings_override_and_inherit_defaults() {
        let loaded = mac(concat!(
            "[keybindings]\n",
            "\"cmd+d\" = \"split_down\"\n",
            "\"cmd+shift+u\" = { send_text = \"\\u001b[1;2D\" }\n",
            "\"ctrl+1\" = { goto_tab = 1 }\n",
        ));
        assert!(loaded.diagnostics.is_empty(), "{:?}", messages(&loaded));
        assert_eq!(bound(&loaded, "cmd+d"), Some(Action::SplitDown));
        assert_eq!(
            bound(&loaded, "cmd+shift+u"),
            Some(Action::SendText("\u{1b}[1;2D".into()))
        );
        assert_eq!(bound(&loaded, "ctrl+1"), Some(Action::GotoTab(1)));
        // Untouched defaults remain.
        assert_eq!(bound(&loaded, "cmd+t"), Some(Action::NewTab));
        let defaults = Keybindings::defaults(Platform::MacOs).len();
        assert_eq!(loaded.config.keybindings.len(), defaults + 2);
    }

    #[test]
    fn none_unbinds_a_default() {
        let loaded = mac("[keybindings]\n\"cmd+k\" = \"none\"\n\"cmd+shift+x\" = \"none\"\n");
        assert!(loaded.diagnostics.is_empty());
        let kb = &loaded.config.keybindings;
        assert_eq!(kb.get(&combo("cmd+k")), None);
        assert!(kb.is_unbound(&combo("cmd+k")));
        let ev = KeyEvent {
            key: Key::Char('k'),
            mods: Modifiers::SUPER,
            ..Default::default()
        };
        assert_eq!(kb.lookup(&ev), None);
    }

    #[test]
    fn inheritance_can_be_turned_off() {
        let loaded = ok(
            "keybindings_inherit_defaults = false\n[keybindings]\n\"ctrl+shift+e\" = \"split_right\"\n",
        );
        assert!(!loaded.config.keybindings_inherit_defaults);
        assert_eq!(loaded.config.keybindings.len(), 1);
        assert_eq!(bound(&loaded, "ctrl+shift+e"), Some(Action::SplitRight));
        // Also accepted after the [keybindings] header, where TOML puts it
        // when written at the end of the file.
        let inside = ok(
            "[keybindings]\n\"ctrl+shift+e\" = \"split_right\"\nkeybindings_inherit_defaults = false\n",
        );
        assert!(inside.diagnostics.is_empty(), "{:?}", messages(&inside));
        assert_eq!(inside.config.keybindings, loaded.config.keybindings);
        // Without [keybindings] at all: no bindings.
        assert!(
            ok("keybindings_inherit_defaults = false\n")
                .config
                .keybindings
                .is_empty()
        );
        assert!(ok("keybindings_inherit_defaults = \"no\"\n").has_errors());
    }

    #[test]
    fn platform_tables_apply_only_on_their_platform() {
        let src = concat!(
            "[keybindings]\n",
            "\"ctrl+shift+e\" = \"split_down\"\n",
            "[keybindings.macos]\n",
            "\"cmd+e\" = \"split_right\"\n",
            "\"ctrl+shift+e\" = \"new_tab\"\n",
            "[keybindings.linux]\n",
            "\"super+e\" = \"split_right\"\n",
            "\"bogus+e\" = \"copy\"\n",
        );
        let on_mac = mac(src);
        assert_eq!(bound(&on_mac, "cmd+e"), Some(Action::SplitRight));
        assert_eq!(bound(&on_mac, "ctrl+shift+e"), Some(Action::NewTab));
        let on_linux = ok(src);
        // On Linux "super" and "cmd" are the same modifier.
        assert_eq!(bound(&on_linux, "super+e"), Some(Action::SplitRight));
        assert_eq!(bound(&on_linux, "ctrl+shift+e"), Some(Action::SplitDown));
        // The other platform's table is still checked.
        for loaded in [&on_mac, &on_linux] {
            let [d] = loaded.diagnostics.as_slice() else {
                panic!("{:?}", loaded.diagnostics)
            };
            assert_eq!(d.key, "keybindings.linux.\"bogus+e\"");
            assert_eq!(d.location, Some(Location { line: 8, column: 1 }));
        }
    }

    #[test]
    fn invalid_keybindings_are_skipped_with_errors() {
        let loaded = ok(concat!(
            "[keybindings]\n",
            "\"ctrl+shift+nope\" = \"copy\"\n",
            "\"ctrl+shift+c\" = \"cpoy\"\n",
            "\"ctrl+shift+v\" = { goto_tab = 0 }\n",
            "\"ctrl+alt+t\" = 7\n",
            "\"ctrl+alt+n\" = \"new_window\"\n",
        ));
        assert_eq!(bound(&loaded, "ctrl+alt+n"), Some(Action::NewWindow));
        // Rejected entries leave the defaults in place.
        assert_eq!(bound(&loaded, "ctrl+shift+c"), Some(Action::Copy));
        assert_eq!(bound(&loaded, "ctrl+shift+v"), Some(Action::Paste));
        assert_eq!(bound(&loaded, "ctrl+alt+t"), None);
        let m = messages(&loaded);
        assert_eq!(m.len(), 4, "{m:?}");
        assert_eq!(
            m[0],
            "line 2, column 1: invalid key combo `ctrl+shift+nope`: unknown key `nope`; binding ignored"
        );
        assert_eq!(
            m[1],
            "line 3, column 18: keybindings.\"ctrl+shift+c\": unknown action `cpoy` \
             (did you mean `copy`?); binding ignored"
        );
        assert!(m[2].contains("tab number 0 out of range"), "{}", m[2]);
        assert!(m[3].contains("expected an action name"), "{}", m[3]);
        assert!(
            loaded
                .diagnostics
                .iter()
                .all(|d| d.severity == Severity::Error)
        );
    }

    #[test]
    fn hyper_bindings_are_refused_and_meta_is_cmd() {
        let loaded =
            mac("[keybindings]\n\"hyper+p\" = \"new_tab\"\n\"meta+p\" = \"command_palette\"\n");
        assert_eq!(bound(&loaded, "cmd+p"), Some(Action::CommandPalette));
        let m = messages(&loaded);
        assert_eq!(m.len(), 1, "{m:?}");
        assert!(m[0].contains("no keyboard reports `hyper`"), "{}", m[0]);
    }

    #[test]
    fn duplicate_combos_warn_and_the_later_wins() {
        let loaded =
            mac("[keybindings]\n\"cmd+d\" = \"split_down\"\n\"command+D\" = \"new_tab\"\n");
        assert_eq!(bound(&loaded, "cmd+d"), Some(Action::NewTab));
        let [d] = loaded.diagnostics.as_slice() else {
            panic!()
        };
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(d.location, Some(Location { line: 3, column: 1 }));
        assert_eq!(
            d.message,
            "`command+D` is the same key combo as `cmd+d`, which it replaces"
        );
    }

    #[test]
    fn keybindings_must_be_a_table() {
        let loaded = ok("keybindings = \"vim\"\n");
        assert_eq!(
            loaded.config.keybindings,
            Keybindings::defaults(Platform::Linux)
        );
        assert!(loaded.has_errors());
    }

    #[test]
    fn named_key_bindings_work_with_lookup() {
        let loaded =
            ok("[keybindings]\n\"alt+left\" = \"none\"\n\"ctrl+alt+left\" = \"focus_pane_left\"\n");
        let kb = &loaded.config.keybindings;
        let ev = |mods| KeyEvent {
            key: Key::Named(NamedKey::ArrowLeft),
            mods,
            ..Default::default()
        };
        assert_eq!(kb.lookup(&ev(Modifiers::ALT)), None);
        assert_eq!(
            kb.lookup(&ev(Modifiers::ALT | Modifiers::CTRL))
                .map(|b| &b.action),
            Some(&Action::FocusPaneLeft)
        );
    }

    #[test]
    fn location_counts_lines_and_characters() {
        let src = "a\nżółw = 1\n";
        assert_eq!(Location::of_offset(src, 0), Location { line: 1, column: 1 });
        assert_eq!(Location::of_offset(src, 2), Location { line: 2, column: 1 });
        // After "żółw" (7 bytes, 4 characters).
        assert_eq!(Location::of_offset(src, 9), Location { line: 2, column: 5 });
        // Inside a multi-byte character, and past the end.
        assert_eq!(Location::of_offset(src, 3), Location { line: 2, column: 1 });
        assert_eq!(Location::of_offset(src, 999).line, 3);
    }

    #[test]
    fn render_is_compiler_style() {
        let loaded = ok("[font]\nsize = 1\n");
        let d = &loaded.diagnostics[0];
        assert_eq!(
            d.render(Some(Path::new("/c/meltty.toml"))),
            "/c/meltty.toml:2:8: error: font.size: 1 is out of range, expected 4 to 256; \
             using the default (11)"
        );
        assert!(d.render(None).starts_with("2:8: error: "));
    }

    #[test]
    fn load_reads_files_and_tolerates_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meltty.toml");
        assert_eq!(
            load_for(&path, Platform::Linux).unwrap(),
            LoadedConfig::defaults(Platform::Linux)
        );
        std::fs::write(&path, "[font]\nsize = 15\n").unwrap();
        assert_eq!(
            load_for(&path, Platform::Linux).unwrap().config.font.size,
            15.0
        );

        std::fs::write(&path, "[font\n").unwrap();
        let err = load_for(&path, Platform::Linux).unwrap_err();
        assert_eq!(err.path(), Some(path.as_path()));
        assert!(
            err.to_string()
                .starts_with(&format!("{}: line 1", path.display())),
            "{err}"
        );

        std::fs::write(&path, [0xff, 0xfe, b'\n']).unwrap();
        assert!(matches!(
            load_for(&path, Platform::Linux),
            Err(ConfigError::Read { .. })
        ));
        // A directory is not a config file.
        assert!(matches!(
            load_for(dir.path(), Platform::Linux),
            Err(ConfigError::Read { .. })
        ));
    }

    #[test]
    fn read_config_text_reads_the_file_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meltty.toml");
        assert_eq!(read_config_text(&path).unwrap(), None);
        std::fs::write(&path, "[font\n").unwrap();
        assert_eq!(read_config_text(&path).unwrap().as_deref(), Some("[font\n"));
        assert!(matches!(
            read_config_text(dir.path()),
            Err(ConfigError::Read { .. })
        ));
    }

    #[test]
    fn huge_files_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meltty.toml");
        let line = "# padding padding padding padding padding padding padding\n";
        let big = line.repeat((MAX_CONFIG_FILE_SIZE as usize / line.len()) + 1);
        std::fs::write(&path, big).unwrap();
        assert!(matches!(
            load_for(&path, Platform::Linux),
            Err(ConfigError::TooLarge { .. })
        ));
    }

    #[test]
    fn tidy_message_speaks_toml() {
        assert_eq!(
            tidy_message("invalid type: string \"x\", expected struct FontConfig"),
            "invalid type: string \"x\", expected a table"
        );
        assert_eq!(
            tidy_message("invalid type: floating point `1.5`, expected i64"),
            "invalid type: float `1.5`, expected an integer"
        );
    }

    #[test]
    fn timestamps_format_is_checked() {
        let loaded = ok("[terminal]\ntimestamps_format = \"%H:%M\"\n");
        assert_eq!(
            loaded.config.terminal.timestamps_format.as_deref(),
            Some("%H:%M")
        );
        assert!(!loaded.has_errors());
        for bad in [
            "\"\"",
            "\"  \"",
            "\"%H\\u0000\"",
            "\"%H\\n\"",
            &format!("\"{}\"", "%Y".repeat(17)),
        ] {
            let loaded = ok(&format!("[terminal]\ntimestamps_format = {bad}\n"));
            assert_eq!(loaded.config.terminal.timestamps_format, None, "{bad}");
            let [d] = loaded.diagnostics.as_slice() else {
                panic!("{bad}: {:?}", loaded.diagnostics)
            };
            assert_eq!(d.key, "terminal.timestamps_format");
        }
    }

    #[test]
    fn display_path_quotes_when_needed() {
        assert_eq!(
            display_path(&[key("window"), key("opacity")]),
            "window.opacity"
        );
        assert_eq!(
            display_path(&[key("keybindings"), key("cmd+d")]),
            "keybindings.\"cmd+d\""
        );
        assert_eq!(
            display_path(&[key("font"), key("features"), Seg::Index(2)]),
            "font.features[2]"
        );
    }
}
