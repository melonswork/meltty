//! Loading the configuration, and turning it into the settings of the
//! other crates (terminal, fonts, program to run).
//!
//! The file never stops meltty from starting: read and syntax errors fall
//! back to the defaults, invalid values to their defaults, and every
//! problem is logged with its location. The window shows the first one
//! too ([`problems_notice`], [`error_notice`]): started from the Dock or
//! a desktop file, nobody sees the log. On a live reload a broken file
//! keeps the configuration in effect (see `app.rs`); [`Changes`] says what
//! the windows must re-apply.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use meltty_config::schema::CursorStyle as ConfigCursorStyle;
use meltty_config::{Config, ConfigError, LoadedConfig, Platform, Severity};
use meltty_font::{FeatureSetting, FontSpec};
use meltty_pty::Program;
use meltty_term::{CursorShape, CursorStyle, Palette, TermConfig};

/// The configuration in effect and where it came from.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The config file path (it may not exist). `None` only when there is
    /// no home directory and no `--config`.
    pub path: Option<PathBuf>,
    /// The configuration.
    pub config: Config,
}

/// Load the configuration from `--config PATH` or the default location,
/// logging every problem.
pub fn load(explicit: Option<&Path>) -> Settings {
    load_from(meltty_config::config_path(explicit), explicit.is_some()).0
}

/// Load the configuration from `path` (`None`: no home directory),
/// logging every problem. Also returns what the window shows about them.
/// `named`: the file was named with `--config`, so its absence is worth
/// a word (a typo would silently give the defaults); the default file
/// may well not exist.
pub fn load_from(path: Option<PathBuf>, named: bool) -> (Settings, Option<String>) {
    let (config, notice) = match &path {
        Some(path) if named && matches!(path.try_exists(), Ok(false)) => {
            let (config, notice) = load_file(path);
            log::warn!(
                "--config {}: no such file; using the defaults until it is created",
                path.display()
            );
            (config, notice.or_else(|| Some(missing_notice(path))))
        }
        Some(path) => load_file(path),
        None => {
            log::warn!("no home directory: using the default configuration");
            (LoadedConfig::defaults(Platform::current()), None)
        }
    };
    let settings = Settings {
        path,
        config: config.config,
    };
    (settings, notice)
}

fn load_file(path: &Path) -> (LoadedConfig, Option<String>) {
    match meltty_config::load(path) {
        Ok(loaded) => {
            report(&loaded, path);
            log::debug!("configuration: {}", path.display());
            let notice = problems_notice(&loaded, path);
            (loaded, notice)
        }
        Err(e) => {
            log::error!("{e}; using the default configuration");
            let notice = error_notice(&e, "using the defaults");
            (LoadedConfig::defaults(Platform::current()), Some(notice))
        }
    }
}

/// What a window shows about the problems found loading the file at
/// `path` (all of them are logged): how many there are, a way to see
/// them all (`meltty --check-config`) and the first error, else the first
/// warning. `None` without problems.
pub fn problems_notice(loaded: &LoadedConfig, path: &Path) -> Option<String> {
    let diagnostics = &loaded.diagnostics;
    let first = diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .or_else(|| diagnostics.first())?;
    let name = file_name(path);
    Some(match diagnostics.len() {
        1 => format!("{name}: {first}"),
        n => format!("{name} ({n} problems, all in `meltty --check-config`): {first}"),
    })
}

/// What `meltty --check-config` prints about the file `explicit` (as
/// `--config`) or the default one: one problem per line, or a line saying
/// there are none; and whether there were none.
pub fn check(explicit: Option<&Path>) -> (String, bool) {
    let Some(path) = meltty_config::config_path(explicit) else {
        return ("no home directory: no configuration file\n".into(), true);
    };
    let shown = shown_path(&path);
    if matches!(path.try_exists(), Ok(false)) {
        return (
            format!("{shown}: no such file (the defaults apply)\n"),
            true,
        );
    }
    match meltty_config::load(&path) {
        Ok(loaded) if loaded.diagnostics.is_empty() => (format!("{shown}: no problems\n"), true),
        Ok(loaded) => {
            let mut out = String::new();
            for d in &loaded.diagnostics {
                out.push_str(&d.render(Some(&path)));
                out.push('\n');
            }
            (out, false)
        }
        Err(e) => (
            format!("{}\n", error_notice(&e, "it is not applied")),
            false,
        ),
    }
}

/// What a window shows about a file named with `--config` that does not
/// exist: its whole path, where a typo shows, last (a long one is cut).
fn missing_notice(path: &Path) -> String {
    format!(
        "--config file not found, using the defaults: {}",
        shown_path(path)
    )
}

/// What a window shows about a file that could not be loaded at all;
/// `fallback` says what meltty does instead.
pub fn error_notice(error: &ConfigError, fallback: &str) -> String {
    match error {
        ConfigError::Syntax { path, diagnostic } => {
            let name = path.as_deref().map_or_else(|| "config".into(), file_name);
            format!("{name}: {diagnostic}; {fallback}")
        }
        other => format!("{other}; {fallback}"),
    }
}

/// `path` with the links of its directory resolved (`/tmp` is
/// `/private/tmp` on macOS), so that a config file has one name whether
/// it exists yet or not; as it is when the directory does not exist.
pub fn resolved(path: &Path) -> PathBuf {
    match (path.parent().map(std::fs::canonicalize), path.file_name()) {
        (Some(Ok(dir)), Some(name)) => dir.join(name),
        _ => path.to_owned(),
    }
}

/// Whether `path` is the default config file (not one named with
/// `--config`), by whatever path.
pub fn is_default_file(path: &Path) -> bool {
    meltty_config::default_config_path().is_some_and(|default| resolved(&default) == resolved(path))
}

/// `path` for people: with `~` for the home directory.
pub fn shown_path(path: &Path) -> String {
    meltty_config::path::tilde_path(path, meltty_config::path::home_dir().as_deref())
}

/// The file name of `path`, for short messages.
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Log the diagnostics of a loaded configuration.
pub fn report(loaded: &LoadedConfig, path: &Path) {
    for d in &loaded.diagnostics {
        let message = d.render(Some(path));
        match d.severity {
            Severity::Warning => log::warn!("{message}"),
            Severity::Error => log::error!("{message}"),
        }
    }
}

/// What a configuration change means for running windows. Options that
/// only matter when something is created (window size, startup mode,
/// shell, environment) apply to new windows and panes by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changes {
    /// The fonts must be reconfigured (and the panes laid out again).
    pub fonts: bool,
    /// The panes must be laid out again (padding, dividers, title bar,
    /// tab bar).
    pub layout: bool,
    /// The terminals get new settings: colours, scrollback length, cursor
    /// style.
    pub terminal: bool,
    /// Window translucency or blur changed.
    pub transparency: bool,
    /// The window decorations changed.
    pub decorations: bool,
    /// Cursor blinking changed.
    pub blink: bool,
}

impl Changes {
    /// What changed from `old` to `new`.
    pub fn between(old: &Config, new: &Config) -> Changes {
        let fonts = old.font != new.font;
        Changes {
            fonts,
            layout: fonts
                || old.window.padding != new.window.padding
                || old.panes.divider_width != new.panes.divider_width
                || old.window.decorations != new.window.decorations
                || old.tabs.visibility != new.tabs.visibility
                || old.tabs.position != new.tabs.position
                || old.panes.handles != new.panes.handles,
            terminal: term_config(old) != term_config(new),
            transparency: old.window.opacity != new.window.opacity
                || old.window.blur != new.window.blur,
            decorations: old.window.decorations != new.window.decorations,
            blink: old.cursor.blink != new.cursor.blink
                || old.cursor.blink_interval_ms != new.cursor.blink_interval_ms,
        }
    }
}

/// A config colour as a terminal colour.
pub fn term_rgb(c: meltty_config::Rgb) -> meltty_term::Rgb {
    meltty_term::Rgb::new(c.r, c.g, c.b)
}

/// The terminal settings of a configuration.
pub fn term_config(config: &Config) -> TermConfig {
    let colors = &config.colors;
    let mut palette = Palette::from_base16(
        [meltty_term::Rgb::default(); 16],
        term_rgb(colors.foreground),
        term_rgb(colors.background),
    );
    for (slot, c) in palette.colors.iter_mut().zip(colors.palette()) {
        *slot = term_rgb(c);
    }
    palette.cursor = Some(term_rgb(colors.cursor));
    palette.cursor_text = Some(term_rgb(colors.cursor_text));
    palette.selection_background = Some(term_rgb(colors.selection_background));
    palette.selection_foreground = colors.selection_foreground.map(term_rgb);
    let shape = match config.cursor.style {
        ConfigCursorStyle::Block => CursorShape::Block,
        ConfigCursorStyle::Bar => CursorShape::Bar,
        ConfigCursorStyle::Underline => CursorShape::Underline,
    };
    TermConfig {
        scrollback_lines: config.terminal.scrollback_lines,
        palette,
        grapheme_clustering: config.terminal.grapheme_clustering,
        cursor_style: CursorStyle {
            shape,
            blinking: config.cursor.blink,
        },
        image_memory_limit: (config.terminal.image_memory_limit_mb as usize) << 20,
        word_separators: config.mouse.word_separators.clone(),
        osc52_copy: config.terminal.osc52.allows_copy(),
        ..TermConfig::default()
    }
}

/// The font settings of a configuration.
pub fn font_spec(config: &Config) -> FontSpec {
    let font = &config.font;
    let family = |name: &str| -> Option<String> {
        let name = name.trim();
        // "monospace" is the system default: let the font crate pick it.
        (!name.is_empty() && !name.eq_ignore_ascii_case("monospace")).then(|| name.to_owned())
    };
    let mut features = Vec::new();
    if !font.ligatures {
        for tag in ["liga", "clig", "dlig", "calt"] {
            if let Ok(f) = FeatureSetting::new(tag, 0) {
                features.push(f);
            }
        }
    }
    features.extend(font.features.iter().map(|f| FeatureSetting {
        tag: f.tag,
        value: f.value,
    }));
    FontSpec {
        family: family(&font.family),
        bold_family: font.bold_family.as_deref().and_then(family),
        italic_family: font.italic_family.as_deref().and_then(family),
        bold_italic_family: font.bold_italic_family.as_deref().and_then(family),
        fallback: font.fallback.clone(),
        size: font.size,
        features,
        line_height: font.line_height,
        cell_width: font.cell_width,
        thicken: if font.thicken { 1.0 } else { 0.0 },
        builtin_glyphs: font.builtin_box_drawing,
        ..FontSpec::default()
    }
}

/// What a new pane runs: `-e COMMAND`, else `terminal.shell` (with
/// `shell_args`), else the login shell. Returns the program and whether
/// to start it as a login shell.
pub fn program(config: &Config, command: Option<&[OsString]>) -> (Program, bool) {
    if let Some((program, args)) = command.and_then(|c| c.split_first()) {
        let program = Program::Command {
            program: program.clone(),
            args: args.to_vec(),
        };
        return (program, false);
    }
    match config.terminal.shell.as_deref().map(str::trim) {
        Some(shell) if !shell.is_empty() => {
            if config.terminal.shell_args.is_empty() {
                (Program::Shell(PathBuf::from(shell)), true)
            } else {
                let program = Program::Command {
                    program: shell.into(),
                    args: config.terminal.shell_args.iter().map(Into::into).collect(),
                };
                (program, false)
            }
        }
        _ => (Program::DefaultShell, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_show_the_first_problem() {
        let path = Path::new("/home/u/.config/meltty/meltty.toml");
        let clean = meltty_config::parse("[font]\nsize = 14\n").unwrap();
        assert_eq!(problems_notice(&clean, path), None);

        let src = "[font]\nsise = 14\n[window]\nopacity = 1.5\nlines = 1\n";
        let loaded = meltty_config::parse(src).unwrap();
        let notice = problems_notice(&loaded, path).unwrap();
        // The first error goes before the warning about the unknown key.
        assert!(
            notice.starts_with(
                "meltty.toml (3 problems, all in `meltty --check-config`): \
                 line 4, column 11: window.opacity: 1.5 is out of range"
            ),
            "{notice}"
        );

        let warning = meltty_config::parse("[font]\nsise = 14\n").unwrap();
        let notice = problems_notice(&warning, path).unwrap();
        assert!(
            notice.starts_with("meltty.toml: line 2, column 1: unknown key"),
            "{notice}"
        );
    }

    #[test]
    fn notices_show_why_a_file_was_not_loaded() {
        let path = Path::new("/home/u/.config/meltty/meltty.toml");
        let Err(e) = meltty_config::parse("[font\n") else {
            panic!("a syntax error");
        };
        let e = ConfigError::Syntax {
            path: Some(path.to_owned()),
            diagnostic: match e {
                ConfigError::Syntax { diagnostic, .. } => diagnostic,
                other => panic!("{other}"),
            },
        };
        let notice = error_notice(&e, "not applied");
        assert!(
            notice.starts_with("meltty.toml: line 1, column "),
            "{notice}"
        );
        assert!(notice.ends_with("; not applied"), "{notice}");
    }

    #[test]
    fn a_theme_following_the_system_changes_the_terminals() {
        let old = Config::default();
        let mut new = old.clone();
        new.set_system_appearance(meltty_config::Appearance::Light);
        let light = meltty_config::builtin_theme(meltty_config::DEFAULT_LIGHT_THEME).unwrap();
        assert_eq!(new.colors, light);
        let changes = Changes::between(&old, &new);
        assert!(changes.terminal);
        assert!(!changes.fonts && !changes.layout);
        // A single theme stays.
        let mut single = old.clone();
        single.theme = meltty_config::ThemeSetting::Single("meltty Dark".into());
        single.theme_colors = meltty_config::ThemeColors::both(old.colors.clone());
        let mut switched = single.clone();
        switched.set_system_appearance(meltty_config::Appearance::Light);
        assert_eq!(switched, single);
    }

    #[test]
    fn term_config_uses_the_theme() {
        let config = Config::default();
        let tc = term_config(&config);
        assert_eq!(tc.palette.foreground, term_rgb(config.colors.foreground));
        assert_eq!(tc.palette.background, term_rgb(config.colors.background));
        assert_eq!(tc.palette.colors[1], term_rgb(config.colors.normal.red));
        assert_eq!(tc.palette.colors[9], term_rgb(config.colors.bright.red));
        assert_eq!(tc.palette.colors[196], meltty_term::Rgb::new(255, 0, 0));
        assert_eq!(tc.palette.cursor, Some(term_rgb(config.colors.cursor)));
        assert_eq!(tc.scrollback_lines, config.terminal.scrollback_lines);
        assert_eq!(tc.image_memory_limit, 320 << 20);
        assert_eq!(
            tc.palette.selection_background,
            Some(term_rgb(config.colors.selection_background))
        );
        assert_eq!(tc.palette.selection_foreground, None);
        assert_eq!(tc.word_separators, config.mouse.word_separators);
        assert!(tc.osc52_copy, "programs may copy by default");
        let mut config = Config::default();
        config.terminal.osc52 = meltty_config::schema::Osc52::None;
        assert!(!term_config(&config).osc52_copy);
    }

    #[test]
    fn font_spec_maps_options() {
        let mut config = Config::default();
        config.font.family = "monospace".into();
        config.font.ligatures = false;
        let spec = font_spec(&config);
        assert_eq!(spec.family, None);
        assert_eq!(spec.features.len(), 4);
        assert!(spec.features.iter().all(FeatureSetting::is_off));
        config.font.family = "JetBrains Mono".into();
        assert_eq!(font_spec(&config).family.as_deref(), Some("JetBrains Mono"));
    }

    #[test]
    fn program_choice() {
        let mut config = Config::default();
        assert_eq!(program(&config, None), (Program::DefaultShell, true));
        let cmd = [OsString::from("ls"), OsString::from("-l")];
        let (p, login) = program(&config, Some(&cmd));
        assert!(!login);
        assert!(matches!(p, Program::Command { ref args, .. } if args.len() == 1));
        config.terminal.shell = Some("/bin/zsh".into());
        assert_eq!(
            program(&config, None),
            (Program::Shell("/bin/zsh".into()), true)
        );
        config.terminal.shell_args = vec!["-l".into()];
        assert!(!program(&config, None).1);
        config.terminal.shell = Some("  ".into());
        assert_eq!(program(&config, None).0, Program::DefaultShell);
    }

    #[test]
    fn changes_between_configs() {
        let old = Config::default();
        assert_eq!(Changes::between(&old, &old), Changes::default());

        let mut new = old.clone();
        new.font.size += 1.0;
        let c = Changes::between(&old, &new);
        assert!(c.fonts && c.layout && !c.terminal);

        let mut new = old.clone();
        new.window.padding.x = 20.0;
        let c = Changes::between(&old, &new);
        assert!(c.layout && !c.fonts);

        let mut new = old.clone();
        new.tabs.visibility = meltty_config::schema::TabBarVisibility::Always;
        assert!(Changes::between(&old, &new).layout);
        let mut new = old.clone();
        new.tabs.position = meltty_config::schema::TabBarPosition::Bottom;
        assert!(Changes::between(&old, &new).layout);
        let mut new = old.clone();
        new.panes.handles = meltty_config::PaneHandles::TitleBars;
        assert!(Changes::between(&old, &new).layout, "title bars take room");

        let mut new = old.clone();
        new.colors.background = meltty_config::Rgb::new(1, 2, 3);
        new.terminal.scrollback_lines = 5;
        let c = Changes::between(&old, &new);
        assert!(c.terminal && !c.layout, "{c:?}");

        let mut new = old.clone();
        new.cursor.style = ConfigCursorStyle::Bar;
        assert!(Changes::between(&old, &new).terminal);

        // Double-click word boundaries and selection colours live in the
        // terminal.
        let mut new = old.clone();
        new.mouse.word_separators = ",".into();
        assert!(Changes::between(&old, &new).terminal);
        let mut new = old.clone();
        new.colors.selection_foreground = Some(meltty_config::Rgb::new(1, 1, 1));
        assert!(Changes::between(&old, &new).terminal);

        let mut new = old.clone();
        new.window.opacity = 0.8;
        let c = Changes::between(&old, &new);
        assert!(c.transparency && !c.terminal && !c.layout);

        // Blinking is also the terminal's default cursor style.
        let mut new = old.clone();
        new.cursor.blink = !old.cursor.blink;
        let c = Changes::between(&old, &new);
        assert!(c.blink && c.terminal && !c.transparency);

        // Divider colour, dimming and keybindings are read every frame or
        // key press: nothing to re-apply.
        let mut new = old.clone();
        new.colors.divider = meltty_config::Rgb::new(9, 9, 9);
        new.panes.dim_inactive = 0.5;
        new.keybindings = meltty_config::Keybindings::empty();
        assert_eq!(Changes::between(&old, &new), Changes::default());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = std::env::temp_dir().join("meltty-config-test-missing");
        let settings = load(Some(&dir.join("nope.toml")));
        assert_eq!(settings.config, Config::default());
        assert!(settings.path.is_some());
    }

    #[test]
    fn a_missing_file_named_with_config_is_reported() {
        let dir = std::env::temp_dir().join(format!("meltty-config-named-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("work.toml");
        let (settings, notice) = load_from(Some(path.clone()), true);
        assert_eq!(settings.config, Config::default());
        let notice = notice.expect("a notice");
        assert!(
            notice.starts_with("--config file not found, using the defaults: /"),
            "{notice}"
        );
        assert!(notice.ends_with("/work.toml"), "{notice}");
        // The default file need not exist.
        assert_eq!(load_from(Some(path.clone()), false).1, None);
        // Once it exists, nothing to say.
        std::fs::write(&path, "[font]\nsize = 15\n").unwrap();
        let (settings, notice) = load_from(Some(path.clone()), true);
        assert_eq!(settings.config.font.size, 15.0);
        assert_eq!(notice, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn broken_file_gives_defaults() {
        let dir = std::env::temp_dir().join(format!("meltty-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("broken.toml");
        std::fs::write(&path, "[window\nopacity = ").unwrap();
        let settings = load(Some(&path));
        assert_eq!(settings.config, Config::default());
        std::fs::write(&path, "[window]\nopacity = 0.5\n").unwrap();
        assert_eq!(load(Some(&path)).config.window.opacity, 0.5);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
