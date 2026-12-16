//! Where the config file lives.
//!
//! `$XDG_CONFIG_HOME/meltty/meltty.toml`, else
//! `~/.config/meltty/meltty.toml`, on macOS too (not `~/Library`): the
//! same dotfile works on both systems.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Directory name under the config home.
pub const CONFIG_DIR_NAME: &str = "meltty";

/// File name of the config file.
pub const CONFIG_FILE_NAME: &str = "meltty.toml";

/// The config file to use: `explicit` (from `--config`) if given, with a
/// leading `~` expanded (a launcher's command line or `--config=~/…`
/// gets none from a shell) and made absolute against the current
/// directory; else [`default_config_path`].
///
/// `None` only when no home directory can be determined; run with
/// defaults then.
pub fn config_path(explicit: Option<&Path>) -> Option<PathBuf> {
    resolve_config_path(explicit, |name| std::env::var_os(name), home_dir())
}

/// `$XDG_CONFIG_HOME/meltty/meltty.toml`, else
/// `$HOME/.config/meltty/meltty.toml`.
pub fn default_config_path() -> Option<PathBuf> {
    config_path(None)
}

/// [`config_path`] with the environment and home directory passed in, so
/// it can be tested without touching the process environment.
///
/// Per the XDG Base Directory spec, an empty or relative
/// `XDG_CONFIG_HOME` is ignored.
pub fn resolve_config_path(
    explicit: Option<&Path>,
    env: impl Fn(&str) -> Option<OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(path) = explicit {
        let path = expand_tilde(path, home.as_deref());
        return Some(std::path::absolute(&path).unwrap_or(path));
    }
    let xdg = env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let config_home = match xdg {
        Some(dir) => dir,
        None => home?.join(".config"),
    };
    Some(config_home.join(CONFIG_DIR_NAME).join(CONFIG_FILE_NAME))
}

/// The user's home directory: `$HOME` if set and absolute, else the
/// passwd entry.
pub fn home_dir() -> Option<PathBuf> {
    std::env::home_dir().filter(|p| p.is_absolute())
}

/// Expand a leading `~` or `~/` to `home`. Other paths (including
/// `~user/…`) are returned unchanged.
pub fn expand_tilde(path: &Path, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return path.to_owned();
    };
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.to_owned(),
    }
}

/// `path` as people read it: `~/…` under `home` (not the root
/// directory), else as it is.
pub fn tilde_path(path: &Path, home: Option<&Path>) -> String {
    let rest = home
        .filter(|home| home.parent().is_some())
        .and_then(|home| path.strip_prefix(home).ok());
    match rest {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    fn home() -> Option<PathBuf> {
        Some(PathBuf::from("/home/me"))
    }

    #[test]
    fn uses_xdg_config_home_when_set() {
        assert_eq!(
            resolve_config_path(None, env(&[("XDG_CONFIG_HOME", "/xdg")]), home()),
            Some(PathBuf::from("/xdg/meltty/meltty.toml"))
        );
    }

    #[test]
    fn falls_back_to_dot_config_in_home() {
        assert_eq!(
            resolve_config_path(None, env(&[]), home()),
            Some(PathBuf::from("/home/me/.config/meltty/meltty.toml"))
        );
    }

    #[test]
    fn ignores_empty_or_relative_xdg_config_home() {
        for bad in ["", "relative/dir"] {
            assert_eq!(
                resolve_config_path(None, env(&[("XDG_CONFIG_HOME", bad)]), home()),
                Some(PathBuf::from("/home/me/.config/meltty/meltty.toml")),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn explicit_path_wins_and_is_made_absolute() {
        assert_eq!(
            resolve_config_path(
                Some(Path::new("/etc/meltty.toml")),
                env(&[("XDG_CONFIG_HOME", "/xdg")]),
                home()
            ),
            Some(PathBuf::from("/etc/meltty.toml"))
        );
        let relative = resolve_config_path(Some(Path::new("my.toml")), env(&[]), home()).unwrap();
        assert!(relative.is_absolute());
        assert!(relative.ends_with("my.toml"));
        // `--config=~/…` and launchers pass the `~` on.
        assert_eq!(
            resolve_config_path(Some(Path::new("~/work.toml")), env(&[]), home()),
            Some(PathBuf::from("/home/me/work.toml"))
        );
        let no_home = resolve_config_path(Some(Path::new("~/work.toml")), env(&[]), None).unwrap();
        assert!(no_home.ends_with("~/work.toml"), "{no_home:?}");
    }

    #[test]
    fn no_home_and_no_xdg_means_no_path() {
        assert_eq!(resolve_config_path(None, env(&[]), None), None);
        assert_eq!(
            resolve_config_path(None, env(&[("XDG_CONFIG_HOME", "/xdg")]), None),
            Some(PathBuf::from("/xdg/meltty/meltty.toml"))
        );
    }

    #[test]
    fn expands_leading_tilde_only() {
        let home = Some(Path::new("/home/me"));
        assert_eq!(
            expand_tilde(Path::new("~"), home),
            PathBuf::from("/home/me")
        );
        assert_eq!(
            expand_tilde(Path::new("~/src"), home),
            PathBuf::from("/home/me/src")
        );
        assert_eq!(
            expand_tilde(Path::new("/abs/~"), home),
            PathBuf::from("/abs/~")
        );
        assert_eq!(
            expand_tilde(Path::new("~bob/x"), home),
            PathBuf::from("~bob/x")
        );
        assert_eq!(
            expand_tilde(Path::new("~/src"), None),
            PathBuf::from("~/src")
        );
    }

    #[test]
    fn paths_under_home_are_shown_with_a_tilde() {
        let home = Some(Path::new("/home/me"));
        let shown = |p: &str| tilde_path(Path::new(p), home);
        assert_eq!(
            shown("/home/me/.config/meltty/work.toml"),
            "~/.config/meltty/work.toml"
        );
        assert_eq!(shown("/home/me"), "~");
        assert_eq!(shown("/home/meg/work.toml"), "/home/meg/work.toml");
        assert_eq!(shown("/etc/meltty.toml"), "/etc/meltty.toml");
        assert_eq!(tilde_path(Path::new("/home/me/x"), None), "/home/me/x");
        // A home of `/` would make every path `~/…`.
        assert_eq!(
            tilde_path(Path::new("/etc/x"), Some(Path::new("/"))),
            "/etc/x"
        );
    }

    #[test]
    fn real_environment_gives_an_absolute_path() {
        if let Some(p) = default_config_path() {
            assert!(p.is_absolute());
            assert!(p.ends_with("meltty/meltty.toml"));
        }
    }
}
