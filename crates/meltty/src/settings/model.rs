//! What the settings window shows and changes: the value and default of
//! every option, the config file's problems, and writing a change to the
//! file.
//!
//! A change is checked before it is written: it is applied to the file's
//! text in memory and the result loaded; a value the loader rejects is
//! shown as an error on its row and not written. The written file is
//! loaded the same way and handed to the application to apply, so the
//! settings window never applies anything the file does not say.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use meltty_config::edit::{ConfigEditor, EditError, edit_config_file};
use meltty_config::load::read_config_text;
use meltty_config::options::{
    OptionInfo, OptionValues, default_differs_by_platform, options, same_theme, same_value,
    single_theme_appearance,
};
use meltty_config::{
    Action, Appearance, Config, ConfigError, LoadedConfig, Platform, ThemeMode, parse_at, parse_for,
};
use meltty_input::KeyCombo;

/// The config file does not parse: shown above the pages, and nothing is
/// written until it is fixed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileProblem {
    /// What is wrong, with its line and column.
    pub message: String,
}

/// A change to the file.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Set an option (`None`: back to its default).
    Option {
        /// The path written ([`OptionInfo::write_path`]).
        path: &'static str,
        /// The new value.
        value: Option<toml::Value>,
    },
    /// Bind a key combo (`None` unbinds it).
    Bind(KeyCombo, Option<Action>),
    /// Give a key combo back its default binding.
    ResetBinding(KeyCombo),
}

/// The settings window's view of the configuration.
#[derive(Debug, Clone)]
pub struct Model {
    platform: Platform,
    /// The system's light or dark appearance: which colours a theme that
    /// follows it has.
    appearance: Appearance,
    path: Option<PathBuf>,
    config: Config,
    values: OptionValues,
    defaults: OptionValues,
    default_config: Config,
    /// Why the file cannot be edited, if it cannot.
    pub file_problem: Option<FileProblem>,
    /// Problems the loader found, by option path: shown on their rows.
    problems: HashMap<String, String>,
    /// Edits the loader rejected, by option path.
    rejected: HashMap<&'static str, String>,
    /// Options whose default differs by platform that the file sets (by
    /// the path written): they stay written until reset, even at this
    /// platform's default, for a file shared with the other platform.
    kept: HashSet<&'static str>,
}

impl Model {
    /// The model of `config`, stored at `path`, on `platform` with the
    /// system `appearance`.
    pub fn new(
        config: &Config,
        path: Option<PathBuf>,
        platform: Platform,
        appearance: Appearance,
    ) -> Model {
        let mut model = Model {
            platform,
            appearance,
            path,
            config: config.clone(),
            values: OptionValues::new(config, platform),
            defaults: OptionValues::new(&Config::default_for(platform), platform),
            default_config: Config::default_for(platform),
            file_problem: None,
            problems: HashMap::new(),
            rejected: HashMap::new(),
            kept: HashSet::new(),
        };
        model.refresh(config);
        model
    }

    /// The platform the settings are for.
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// The config file.
    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    /// The configuration in effect.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The defaults, with the theme's colours: what an option goes back to.
    pub fn default_config(&self) -> &Config {
        &self.default_config
    }

    /// The system appearance the colours are shown for.
    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// The system appearance is now `appearance` (shown from the next
    /// [`refresh`](Self::refresh)).
    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = appearance;
    }

    /// Whose theme the terminal windows show, as the theme rows say: the
    /// mode's appearance, the system's while it follows the system. One
    /// theme (`theme = "Nord"`) is always used, as its own appearance's.
    pub fn theme_appearance(&self) -> Appearance {
        let mode = self
            .value("theme.mode")
            .and_then(toml::Value::as_str)
            .and_then(ThemeMode::from_name);
        match mode {
            Some(ThemeMode::Light) => Appearance::Light,
            Some(ThemeMode::Dark) => Appearance::Dark,
            Some(ThemeMode::System) | None => self.appearance,
        }
    }

    /// Show `config` (just applied) and re-read the file for its problems.
    pub fn refresh(&mut self, config: &Config) {
        self.config = config.clone();
        self.config.set_system_appearance(self.appearance);
        let config = &self.config;
        self.values = OptionValues::new(config, self.platform);
        self.default_config =
            defaults_for(config, self.path.as_deref(), self.platform, self.appearance);
        self.defaults = OptionValues::new(&self.default_config, self.platform);
        self.problems.clear();
        self.kept.clear();
        self.file_problem = None;
        let Some(path) = &self.path else {
            return;
        };
        match read_config_text(path) {
            Ok(Some(text)) => match self.parse(&text) {
                Ok(loaded) => {
                    for d in loaded.diagnostics {
                        let message = strip_key(&d.key, &d.message);
                        self.problems.entry(d.key).or_insert(message);
                    }
                    if let Ok(editor) = ConfigEditor::parse(&text) {
                        self.kept = options()
                            .iter()
                            .map(OptionInfo::write_path)
                            .filter(|p| default_differs_by_platform(p))
                            .filter(|p| editor.get(&p.split('.').collect::<Vec<_>>()).is_some())
                            .collect();
                    }
                }
                Err(e) => self.file_problem = Some(problem(&e, path)),
            },
            Ok(None) => {}
            Err(e) => self.file_problem = Some(problem(&e, path)),
        }
    }

    /// The value of the option at `path`; `None` when it is unset.
    pub fn value(&self, path: &str) -> Option<&toml::Value> {
        self.values.get(path)
    }

    /// The default of the option at `path`.
    pub fn default(&self, path: &str) -> Option<&toml::Value> {
        self.defaults.get(path)
    }

    /// Whether the option differs from its default, or is one the file
    /// keeps although it is this platform's default (see
    /// [`default_differs_by_platform`]), or has a value in the file the
    /// loader rejected (it shows the default, but the file is not
    /// right): in each case ↺ removes it.
    pub fn is_modified(&self, option: &OptionInfo) -> bool {
        !same_value(self.value(option.path), self.default(option.path))
            || self.kept.contains(option.write_path())
            || self.file_problem_of(option).is_some()
    }

    /// What is wrong with the option's value: an edit that was not
    /// written, else a problem the loader found in the file.
    pub fn problem(&self, option: &OptionInfo) -> Option<&str> {
        if let Some(message) = self.rejected.get(option.write_path()) {
            return Some(message);
        }
        self.file_problem_of(option)
    }

    /// What the loader found wrong with the option in the file.
    fn file_problem_of(&self, option: &OptionInfo) -> Option<&str> {
        self.problems
            .iter()
            .find(|(key, _)| {
                covers(option.path, key)
                    || covers(option.write_path(), key)
                    // `theme = "nope"` is about every theme row.
                    || covers(key, option.path)
            })
            .map(|(_, m)| m.as_str())
    }

    /// Forget the rejected edit of `option` (the user is editing again).
    pub fn clear_rejected(&mut self, option: &OptionInfo) {
        self.rejected.remove(option.write_path());
    }

    /// Check `change` and write it to the file. Returns the loaded file to
    /// apply when something was written; `Ok(None)` when the file already
    /// said so. A value the loader rejects is not written: `Err` with the
    /// reason, also kept for the row ([`problem`](Self::problem)).
    pub fn commit(&mut self, change: Change) -> Result<Option<LoadedConfig>, String> {
        self.commit_all(vec![change])
    }

    /// The configuration `change` would give, without writing it (a theme
    /// previewed in the terminal windows). `None` while the file cannot be
    /// read or parsed.
    pub fn preview(&self, changes: &[Change]) -> Option<Config> {
        if self.file_problem.is_some() {
            return None;
        }
        let current = match &self.path {
            Some(path) => read_config_text(path).ok()?,
            None => None,
        };
        let mut editor = match &current {
            Some(text) => ConfigEditor::parse(text).ok()?,
            None => ConfigEditor::new_file(),
        };
        for change in changes {
            self.apply(&mut editor, change);
        }
        let mut config = self.parse(&editor.text()).ok()?.config;
        config.set_system_appearance(self.appearance);
        Some(config)
    }

    /// [`commit`](Self::commit) several changes as one write.
    pub fn commit_all(&mut self, changes: Vec<Change>) -> Result<Option<LoadedConfig>, String> {
        let Some(path) = self.path.clone() else {
            return Err("no config file location (no home directory)".to_owned());
        };
        if let Some(problem) = &self.file_problem {
            return Err(problem.message.clone());
        }
        let current = match read_config_text(&path) {
            Ok(text) => text,
            Err(e) => {
                let problem = problem(&e, &path);
                self.file_problem = Some(problem.clone());
                return Err(problem.message);
            }
        };
        // Check in memory first.
        let mut editor = match &current {
            Some(text) => match ConfigEditor::parse(text) {
                Ok(editor) => editor,
                Err(e) => {
                    let problem = problem(&e, &path);
                    self.file_problem = Some(problem.clone());
                    return Err(problem.message);
                }
            },
            None => ConfigEditor::new_file(),
        };
        for change in &changes {
            self.apply(&mut editor, change);
        }
        let text = editor.text();
        let loaded = self.parse(&text).map_err(|e| e.to_string())?;
        for change in &changes {
            let Change::Option { path: key, .. } = change else {
                continue;
            };
            if let Some(d) = loaded.diagnostics.iter().find(|d| covers(key, &d.key)) {
                let message = strip_key(&d.key, &d.message);
                self.rejected.insert(key, message.clone());
                return Err(message);
            }
            self.rejected.remove(key);
        }
        if current.as_deref() == Some(text.as_str()) {
            return Ok(None);
        }
        let written = edit_config_file(&path, |e| {
            for change in &changes {
                self.apply(e, change);
            }
        });
        match written {
            Ok(text) => {
                log::info!("settings: {} written", path.display());
                self.parse(&text).map(Some).map_err(|e| e.to_string())
            }
            Err(EditError::Config(e)) => {
                let problem = problem(&e, &path);
                self.file_problem = Some(problem.clone());
                Err(problem.message)
            }
            Err(e) => {
                log::error!("settings: {e}");
                Err(e.to_string())
            }
        }
    }

    /// Set `key` of `theme` (`mode`, `light` or `dark`) to `value`, or to
    /// its default when `None` or the same. A theme set as one name
    /// (`theme = "Nord"`) becomes the table it amounts to, as in Zed: that
    /// theme in its appearance's place and mode, but only when `key`
    /// changes; a table keeps its other keys as they are written.
    fn apply_theme(&self, editor: &mut ConfigEditor, key: &str, value: Option<&toml::Value>) {
        let is_default = |key: &str, value: Option<&toml::Value>| {
            let default = self.default(&format!("{THEME_PREFIX}{key}"));
            match (
                value.and_then(toml::Value::as_str),
                default.and_then(toml::Value::as_str),
            ) {
                (Some(value), Some(default)) => same_theme(value, default),
                _ => value.is_none(),
            }
        };
        let value = value.filter(|v| !is_default(key, Some(v))).cloned();
        let name = match editor.get(&["theme"]) {
            Some(toml::Value::Table(_)) => {
                editor.set_table(&["theme"], &[(key, value)]);
                return;
            }
            Some(toml::Value::String(name)) => Some(name),
            _ => None,
        };
        let mut parts: Vec<(&str, Option<toml::Value>)> =
            THEME_KEYS.iter().map(|k| (*k, None)).collect();
        if let Some(name) = name {
            let appearance = single_theme_appearance(&name, &self.config);
            let slot = appearance.name();
            for (k, v) in &mut parts {
                if *k == "mode" {
                    *v = Some(toml::Value::String(slot.to_owned()));
                } else if *k == slot {
                    *v =
                        Some(toml::Value::String(name.clone())).filter(|v| !is_default(k, Some(v)));
                }
            }
            // The one theme already says so: it stays as written.
            let says = parts.iter().find(|(k, _)| *k == key).map(|(_, v)| v);
            if says.is_some_and(|says| same_part(says.as_ref(), value.as_ref())) {
                return;
            }
        }
        if let Some((_, v)) = parts.iter_mut().find(|(k, _)| *k == key) {
            *v = value;
        }
        editor.set_table(&["theme"], &parts);
    }

    /// Load config text as the file at the model's path: theme files are
    /// found next to it, as the loader finds them.
    fn parse(&self, text: &str) -> Result<LoadedConfig, ConfigError> {
        match &self.path {
            Some(path) => parse_at(text, self.platform, path),
            None => parse_for(text, self.platform),
        }
    }

    fn apply(&self, editor: &mut ConfigEditor, change: &Change) {
        match change {
            Change::Option { path, value } if path.starts_with(THEME_PREFIX) => {
                self.apply_theme(editor, &path[THEME_PREFIX.len()..], value.as_ref());
            }
            Change::Option { path, value } => {
                let keys: Vec<&str> = path.split('.').collect();
                // `keybindings_inherit_defaults` may sit in [keybindings].
                if *path == INHERIT_KEY && editor.get(&["keybindings", INHERIT_KEY]).is_some() {
                    editor.remove(&["keybindings", INHERIT_KEY]);
                }
                // A value set back to the default is removed, except one
                // whose default differs by platform that the file already
                // sets: on the other platform it is not the default.
                let default = if self.kept.contains(path) {
                    None
                } else {
                    self.default(path)
                };
                editor.set_option(&keys, value.as_ref(), default);
            }
            Change::Bind(combo, action) => {
                editor.set_binding(*combo, action.as_ref(), self.platform)
            }
            Change::ResetBinding(combo) => editor.reset_binding(*combo, self.platform),
        }
    }
}

const INHERIT_KEY: &str = "keybindings_inherit_defaults";

/// The theme rows' paths start with this (`theme.mode` …).
const THEME_PREFIX: &str = "theme.";

/// The keys of `theme = { … }`, in the order they are written.
const THEME_KEYS: [&str; 3] = ["mode", "light", "dark"];

/// Whether two values of a key of `theme` (`None`: left out) say the
/// same, theme names as the loader matches them.
fn same_part(a: Option<&toml::Value>, b: Option<&toml::Value>) -> bool {
    match (
        a.and_then(toml::Value::as_str),
        b.and_then(toml::Value::as_str),
    ) {
        (Some(a), Some(b)) => same_theme(a, b),
        _ => a == b,
    }
}

/// The defaults an option of `config`, stored at `path`, goes back to:
/// the platform's, with the colours of the theme in effect for the
/// system `appearance` (a built-in theme or a theme file).
pub fn defaults_for(
    config: &Config,
    path: Option<&Path>,
    platform: Platform,
    appearance: Appearance,
) -> Config {
    let mut defaults = Config::default_for(platform);
    let dir = path.and_then(Path::parent);
    let name = config.theme.active(appearance);
    if let Some(colors) = meltty_config::theme_colors_by_name(name, dir) {
        defaults.colors = colors;
    }
    defaults
}

/// Whether a diagnostic about `key` is about the option at `path`.
fn covers(path: &str, key: &str) -> bool {
    key == path
        || key
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
}

/// A message without the `key: ` it starts with.
fn strip_key(key: &str, message: &str) -> String {
    message
        .strip_prefix(key)
        .and_then(|m| m.strip_prefix(": "))
        .unwrap_or(message)
        .to_owned()
}

fn problem(e: &ConfigError, path: &std::path::Path) -> FileProblem {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let message = match e {
        ConfigError::Syntax { diagnostic, .. } => {
            let at = diagnostic
                .location
                .map(|l| format!(" line {}, column {}", l.line, l.column))
                .unwrap_or_default();
            format!("{name}{at}: {}", diagnostic.message)
        }
        other => other.to_string(),
    };
    FileProblem { message }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use meltty_config::options::option;

    use super::*;

    fn model(src: Option<&str>) -> (tempfile::TempDir, Model) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meltty.toml");
        if let Some(src) = src {
            fs::write(&path, src).unwrap();
        }
        let config = meltty_config::load_for(&path, Platform::Linux)
            .map(|l| l.config)
            .unwrap_or_else(|_| Config::default_for(Platform::Linux));
        let model = Model::new(&config, Some(path), Platform::Linux, Appearance::Dark);
        (dir, model)
    }

    fn set(path: &'static str, value: toml::Value) -> Change {
        Change::Option {
            path,
            value: Some(value),
        }
    }

    #[test]
    fn an_invalid_value_in_the_file_counts_as_modified() {
        let (_dir, model) = model(Some("[window]\nopacity = 1.5\n"));
        let opacity = option("window.opacity").unwrap();
        assert!(model.problem(opacity).is_some());
        assert!(model.is_modified(opacity));
        assert!(!model.is_modified(option("window.columns").unwrap()));
    }

    #[test]
    fn values_defaults_and_modified_marks() {
        let (_dir, model) = model(Some("[window]\nopacity = 0.5\n"));
        let opacity = option("window.opacity").unwrap();
        assert_eq!(
            model.value("window.opacity"),
            Some(&toml::Value::Float(0.5))
        );
        assert!(model.is_modified(opacity));
        assert!(!model.is_modified(option("window.columns").unwrap()));
        assert!(model.file_problem.is_none());
    }

    #[test]
    fn a_commit_writes_the_file_and_returns_it_loaded() {
        let (dir, mut model) = model(Some("# mine\n"));
        let loaded = model
            .commit(set("window.opacity", toml::Value::Float(0.75)))
            .unwrap()
            .expect("written");
        assert_eq!(loaded.config.window.opacity, 0.75);
        let text = fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        assert_eq!(text, "# mine\n\n[window]\nopacity = 0.75\n");
        model.refresh(&loaded.config);
        // The same value again: nothing to write.
        assert_eq!(
            model.commit(set("window.opacity", toml::Value::Float(0.75))),
            Ok(None)
        );
        // Back to the default: the key goes.
        let loaded = model
            .commit(Change::Option {
                path: "window.opacity",
                value: None,
            })
            .unwrap()
            .unwrap();
        assert_eq!(loaded.config.window.opacity, 1.0);
        let text = fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        assert_eq!(text, "# mine\n");
    }

    #[test]
    fn values_whose_default_differs_by_platform_stay_once_written() {
        // A file shared with a Mac: 11 is Linux's default, not the Mac's.
        let (dir, mut m) = model(Some("[font]\nsize = 13.0\n"));
        let file = || fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        let size = option("font.size").unwrap();
        let linux_default = toml::Value::Float(11.0);
        assert!(m.is_modified(size));
        let loaded = m.commit(set("font.size", linux_default.clone())).unwrap();
        m.refresh(&loaded.unwrap().config);
        assert_eq!(file(), "[font]\nsize = 11.0\n", "kept at the default");
        assert!(m.is_modified(size), "↺ still removes it");
        let reset = Change::Option {
            path: "font.size",
            value: None,
        };
        let loaded = m.commit(reset).unwrap();
        m.refresh(&loaded.unwrap().config);
        assert_eq!(file(), "");
        assert!(!m.is_modified(size));
        // Not in the file: the default is not written.
        assert_eq!(m.commit(set("font.size", linux_default)), Ok(None));
        assert_eq!(file(), "");
        // Other options go back to their default as before.
        let (dir, mut m) = model(Some("[window]\nopacity = 0.5\n"));
        m.commit(set("window.opacity", toml::Value::Float(1.0)))
            .unwrap();
        let text = fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        assert_eq!(text, "");
    }

    #[test]
    fn a_preview_loads_the_change_without_writing_it() {
        let src = "# mine\n[font]\nsize = 15.0\n";
        let (dir, model) = model(Some(src));
        let theme = toml::Value::String("meltty-light".into());
        let mode = toml::Value::String("light".into());
        let shown = model
            .preview(&[set("theme.light", theme), set("theme.mode", mode)])
            .expect("a preview");
        let light = meltty_config::builtin_theme("meltty-light").unwrap();
        assert_eq!(shown.colors.background, light.background);
        assert_eq!(shown.font.size, 15.0, "the rest of the file holds");
        let file = fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        assert_eq!(file, src, "nothing is written");
        // A broken file has no previews.
        let (_dir, model) = model_broken();
        let theme = toml::Value::String("meltty-light".into());
        assert!(model.preview(&[set("theme.light", theme)]).is_none());
    }

    fn model_broken() -> (tempfile::TempDir, Model) {
        let (dir, mut model) = model(Some("[font\n"));
        model.refresh(&Config::default_for(Platform::Linux));
        (dir, model)
    }

    #[test]
    fn rejected_values_are_not_written() {
        let (dir, mut model) = model(None);
        let err = model
            .commit(set(
                "mouse.url_modifier",
                toml::Value::String("bogus".into()),
            ))
            .unwrap_err();
        assert!(err.contains("bogus"), "{err}");
        let row = option("mouse.url_modifier").unwrap();
        assert_eq!(model.problem(row), Some(err.as_str()));
        assert!(!dir.path().join("meltty.toml").exists());
        model.clear_rejected(row);
        assert_eq!(model.problem(row), None);
    }

    #[test]
    fn a_broken_file_is_shown_and_never_written() {
        let src = "[window\nopacity = 0.9\n";
        let (dir, mut model) = model(Some(src));
        let problem = model.file_problem.clone().expect("a syntax error");
        assert!(
            problem.message.starts_with("meltty.toml line 1, column"),
            "{problem:?}"
        );
        let err = model.commit(set("window.opacity", toml::Value::Float(0.5)));
        assert!(err.is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join("meltty.toml")).unwrap(),
            src
        );
        // Fixed outside: editable again.
        fs::write(dir.path().join("meltty.toml"), "[window]\nopacity = 0.9\n").unwrap();
        let config = model.config().clone();
        model.refresh(&config);
        assert!(model.file_problem.is_none());
        assert!(
            model
                .commit(set("window.opacity", toml::Value::Float(0.5)))
                .is_ok()
        );
    }

    #[test]
    fn problems_in_the_file_show_on_their_rows() {
        let (_dir, model) = model(Some(
            "[font]\nsize = 9000\nfeatures = [\"+ss01\", \"bad feature\"]\n",
        ));
        let size = option("font.size").unwrap();
        let message = model.problem(size).expect("out of range");
        assert!(!message.starts_with("font.size"), "{message}");
        assert!(model.problem(option("font.features").unwrap()).is_some());
        assert!(model.problem(option("font.family").unwrap()).is_none());
    }

    #[test]
    fn padding_is_written_whole() {
        let (dir, mut model) = model(None);
        let mut padding = toml::Table::new();
        padding.insert("x".into(), toml::Value::Float(10.0));
        padding.insert("y".into(), toml::Value::Float(4.0));
        let loaded = model
            .commit(set("window.padding", toml::Value::Table(padding)))
            .unwrap()
            .unwrap();
        assert_eq!(loaded.config.window.padding.x, 10.0);
        let text = fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        assert!(
            text.ends_with("[window]\npadding = { x = 10.0, y = 4.0 }\n"),
            "{text}"
        );
    }

    #[test]
    fn keybinding_changes_go_to_the_platform_table() {
        let (dir, mut model) = model(None);
        let combo: KeyCombo = "ctrl+shift+d".parse().unwrap();
        let loaded = model
            .commit(Change::Bind(combo, Some(Action::SplitDown)))
            .unwrap()
            .unwrap();
        assert_eq!(
            loaded
                .config
                .keybindings
                .get(&combo)
                .map(|b| b.action.clone()),
            Some(Action::SplitDown)
        );
        let text = fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        assert!(text.contains("[keybindings.linux]"), "{text}");
        model.refresh(&loaded.config);
        let loaded = model.commit(Change::ResetBinding(combo)).unwrap().unwrap();
        assert_eq!(
            loaded.config.keybindings.get(&combo),
            Config::default_for(Platform::Linux).keybindings.get(&combo)
        );
    }

    #[test]
    fn inherit_defaults_inside_the_keybindings_table_is_moved() {
        let (dir, mut model) = model(Some(
            "[keybindings]\nkeybindings_inherit_defaults = false\n",
        ));
        let loaded = model
            .commit(set(INHERIT_KEY, toml::Value::Boolean(true)))
            .unwrap()
            .unwrap();
        assert!(loaded.config.keybindings_inherit_defaults);
        let text = fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        assert!(!text.contains(INHERIT_KEY), "{text}");
    }

    #[test]
    fn theme_files_next_to_the_config_file_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        let light = meltty_config::builtin_theme("meltty Light").unwrap();
        fs::write(
            themes.join("Ember.toml"),
            format!(
                "foreground = \"{}\"\nbackground = \"{}\"\n[normal]\n{}\n[bright]\n{}\n",
                light.foreground,
                light.background,
                ansi(&light.normal),
                ansi(&light.bright),
            ),
        )
        .unwrap();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "theme = \"Ember\"\n").unwrap();
        let config = meltty_config::load_for(&path, Platform::Linux)
            .unwrap()
            .config;
        let mut model = Model::new(
            &config,
            Some(path.clone()),
            Platform::Linux,
            Appearance::Dark,
        );
        let theme = option("theme.light").unwrap();
        assert_eq!(model.problem(theme), None, "the file is found");
        let loaded = model
            .commit(set("window.opacity", toml::Value::Float(0.5)))
            .unwrap()
            .unwrap();
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(loaded.config.colors.background, light.background);
        // Its colours are what the colours go back to.
        model.refresh(&loaded.config);
        let background = option("colors.background").unwrap();
        assert_eq!(
            model.default("colors.background"),
            Some(&toml::Value::String(light.background.to_string()))
        );
        assert!(!model.is_modified(background));
        assert!(!model.is_modified(option("colors.normal.red").unwrap()));
        // A colour set to the theme's is not written as one of its own.
        let value = toml::Value::String(light.background.to_string());
        assert!(
            model
                .commit(set("colors.background", value))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "theme = \"Ember\"\n\n[window]\nopacity = 0.5\n"
        );
    }

    fn ansi(colors: &meltty_config::AnsiColors) -> String {
        let names = [
            "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
        ];
        names
            .iter()
            .zip(colors.to_array())
            .map(|(name, c)| format!("{name} = \"{c}\""))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The file after setting `key` of the theme to `value` in `src`.
    fn theme_written(src: &str, key: &'static str, value: Option<&str>) -> String {
        let (dir, mut model) = model(Some(src));
        let change = Change::Option {
            path: key,
            value: value.map(|v| toml::Value::String(v.into())),
        };
        let written = model.commit(change).expect("accepted");
        let text = fs::read_to_string(dir.path().join("meltty.toml")).unwrap();
        if let Some(loaded) = written {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        }
        text
    }

    #[test]
    fn the_theme_is_written_as_a_mode_and_two_themes() {
        assert_eq!(
            theme_written("", "theme.dark", Some("Nord")),
            "theme = { dark = \"Nord\" }\n"
        );
        // One theme becomes the table it amounts to, as in Zed.
        assert_eq!(
            theme_written("theme = \"Nord\" # cold\n", "theme.mode", Some("light")),
            "theme = { mode = \"light\", dark = \"Nord\" } # cold\n"
        );
        assert_eq!(
            theme_written("theme = \"catppuccin-latte\"\n", "theme.dark", Some("Nord")),
            "theme = { mode = \"light\", light = \"catppuccin-latte\", dark = \"Nord\" }\n"
        );
        // Defaults are left out, the table too when nothing is left.
        assert_eq!(
            theme_written("theme = \"meltty-dark\"\n", "theme.mode", Some("system")),
            ""
        );
        assert_eq!(
            theme_written("theme = { dark = \"Nord\" }\n", "theme.dark", None),
            ""
        );
        // A table keeps its other keys as written, aliases included.
        assert_eq!(
            theme_written(
                "[theme]\nmode = \"system\" # follow\nlight = \"meltty-light\"\n",
                "theme.dark",
                Some("Dracula")
            ),
            "[theme]\nmode = \"system\" # follow\nlight = \"meltty-light\"\ndark = \"Dracula\"\n"
        );
        assert_eq!(
            theme_written(
                "theme = { mode = \"dark\", dark = \"Nord\" }\n",
                "theme.dark",
                Some("meltty-dark")
            ),
            "theme = { mode = \"dark\" }\n",
            "the default under another name"
        );
    }

    #[test]
    fn the_theme_in_effect_is_the_mode_s() {
        let appearance = |src: &str, system: Appearance| {
            let (_dir, mut model) = model(Some(src));
            model.set_appearance(system);
            model.refresh(&model.config().clone());
            model.theme_appearance()
        };
        use Appearance::{Dark, Light};
        assert_eq!(appearance("", Light), Light, "following the system");
        assert_eq!(appearance("", Dark), Dark);
        assert_eq!(appearance("theme = { mode = \"light\" }", Dark), Light);
        assert_eq!(appearance("theme = \"Catppuccin Latte\"", Dark), Light);
        assert_eq!(appearance("theme = \"Nord\"", Light), Dark);
    }

    #[test]
    fn one_theme_stays_as_written_until_a_row_changes() {
        let src = "# mine\ntheme = \"Nord\" # cold\n";
        // What the rows show of it: always dark, Nord, meltty Light.
        for (key, value) in [
            ("theme.mode", Some("dark")),
            ("theme.dark", Some("Nord")),
            ("theme.dark", Some("nord")),
            ("theme.light", Some("meltty-light")),
            ("theme.light", None),
        ] {
            assert_eq!(theme_written(src, key, value), src, "{key} = {value:?}");
        }
        let src = "theme = \"meltty-dark\"\n";
        assert_eq!(theme_written(src, "theme.dark", None), src);
        assert_eq!(theme_written(src, "theme.mode", Some("dark")), src);
        // A change makes it the table.
        assert_eq!(
            theme_written("theme = \"Nord\" # cold\n", "theme.mode", Some("system")),
            "theme = { dark = \"Nord\" } # cold\n"
        );
        assert_eq!(
            theme_written(src, "theme.mode", None),
            "",
            "the default themes, following the system"
        );
    }

    #[test]
    fn keys_cover_their_parts() {
        assert!(covers("font.features", "font.features[1]"));
        assert!(covers("window.padding", "window.padding.y"));
        assert!(!covers("font.size", "font.size_x"));
        assert_eq!(strip_key("a.b", "a.b: bad"), "bad");
        assert_eq!(strip_key("a.b", "other"), "other");
    }
}
