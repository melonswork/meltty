//! Loading the configuration at startup.
//!
//! The file never stops meltty from starting: read and syntax errors fall
//! back to the defaults, invalid values to their defaults, and every
//! problem is logged with its location.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use meltty_config::schema::CursorStyle as ConfigCursorStyle;
use meltty_config::{Config, LoadedConfig, Platform, Severity};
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
    let path = meltty_config::config_path(explicit);
    let config = match &path {
        Some(path) => load_file(path),
        None => {
            log::warn!("no home directory: using the default configuration");
            LoadedConfig::defaults(Platform::current())
        }
    };
    Settings {
        path,
        config: config.config,
    }
}

fn load_file(path: &Path) -> LoadedConfig {
    match meltty_config::load(path) {
        Ok(loaded) => {
            report(&loaded, path);
            log::debug!("configuration: {}", path.display());
            loaded
        }
        Err(e) => {
            log::error!("{e}; using the default configuration");
            LoadedConfig::defaults(Platform::current())
        }
    }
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
    fn missing_file_gives_defaults() {
        let dir = std::env::temp_dir().join("meltty-config-test-missing");
        let settings = load(Some(&dir.join("nope.toml")));
        assert_eq!(settings.config, Config::default());
        assert!(settings.path.is_some());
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
