//! Loading the configuration at startup.
//!
//! The file never stops meltty from starting: read and syntax errors fall
//! back to the defaults, invalid values to their defaults, and every
//! problem is logged with its location.

use std::path::{Path, PathBuf};

use meltty_config::{Config, LoadedConfig, Platform, Severity};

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

#[cfg(test)]
mod tests {
    use super::*;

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
