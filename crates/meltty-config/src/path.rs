//! Where the config file lives.
//!
//! `$XDG_CONFIG_HOME/meltty/meltty.toml`, else
//! `~/.config/meltty/meltty.toml`, on macOS too (not `~/Library`): the
//! same dotfile works on both systems.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// Directory name under the config home.
pub const CONFIG_DIR_NAME: &str = "meltty";

/// File name of the config file.
pub const CONFIG_FILE_NAME: &str = "meltty.toml";

/// The config file to use: `explicit` (from `--config`) if given, with a
/// leading `~` expanded (a launcher's command line or `--config=~/…`
/// gets none from a shell) and made absolute against the current
/// directory; else [`default_config_path`]. Without `..` (see
/// [`without_dot_dot`]): the path is shown, in the settings window and
/// messages, as the file it names.
///
/// `None` only when no home directory can be determined; run with
/// defaults then.
pub fn config_path(explicit: Option<&Path>) -> Option<PathBuf> {
    let path = resolve_config_path(explicit, |name| std::env::var_os(name), home_dir())?;
    Some(without_dot_dot(&path))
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

/// `path` without `..` components (`/home/me/dev/../work.toml` is
/// `/home/me/work.toml`): its directory as the system finds it, links
/// resolved, where that exists; else worked out from the names. A path
/// without `..` stays as it is, links and all (a `~/.config` linking
/// into a dotfiles repository is still `~/.config`).
pub fn without_dot_dot(path: &Path) -> PathBuf {
    if !path.components().any(|c| c == Component::ParentDir) {
        return path.to_owned();
    }
    // `dir/link/..` is where the link points, up one: not `dir`.
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name())
        && let Ok(dir) = std::fs::canonicalize(dir)
    {
        return dir.join(name);
    }
    lexically_without_dot_dot(path)
}

/// `path` with each `..` taking off the name before it; never above the
/// root (`/..` is `/`). `.` components go too.
fn lexically_without_dot_dot(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push("..");
                }
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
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
    fn dot_dot_is_taken_off_by_the_names_where_nothing_exists() {
        let tidy = |p: &str| lexically_without_dot_dot(Path::new(p));
        assert_eq!(
            tidy("/home/me/dev/../work.toml"),
            Path::new("/home/me/work.toml")
        );
        assert_eq!(
            tidy("/home/me/../../../profiles/work.toml"),
            Path::new("/profiles/work.toml")
        );
        assert_eq!(tidy("/a/./b/../../c.toml"), Path::new("/c.toml"));
        assert_eq!(tidy("a/../../c.toml"), Path::new("../c.toml"));
        assert_eq!(tidy("/a/b/.."), Path::new("/a"));
    }

    #[test]
    fn dot_dot_follows_links_where_the_directory_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir_all(root.join("dotfiles/meltty")).unwrap();
        std::os::unix::fs::symlink(root.join("dotfiles/meltty"), root.join("link")).unwrap();
        // Up from the directory the link points to, as `open` goes.
        assert_eq!(
            without_dot_dot(&root.join("link/../work.toml")),
            root.join("dotfiles/work.toml")
        );
        assert_eq!(
            without_dot_dot(&root.join("dotfiles/meltty/../work.toml")),
            root.join("dotfiles/work.toml")
        );
        // Without `..` the link stays, and so does what does not exist.
        let plain = tmp.path().join("link/work.toml");
        assert_eq!(without_dot_dot(&plain), plain);
        assert_eq!(
            without_dot_dot(&root.join("nowhere/../../x/work.toml")),
            root.parent().unwrap().join("x/work.toml")
        );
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
