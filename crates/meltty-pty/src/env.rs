//! The environment of the child process.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Inherited variables that are removed from the child's environment.
///
/// When meltty is started from another terminal (or a multiplexer), its own
/// environment describes *that* terminal. Passed on, these variables make
/// programs in meltty believe they run inside iTerm2, kitty or tmux and pick
/// the wrong escape sequences, colours or integration code.
pub const SCRUBBED_VARS: &[&str] = &[
    // Identity and state of the terminal meltty was launched from.
    "TERM_SESSION_ID",     // Terminal.app, iTerm2 (session restoration)
    "TERM_FEATURES",       // iTerm2
    "LC_TERMINAL",         // iTerm2 (forwarded over ssh by AcceptEnv LC_*)
    "LC_TERMINAL_VERSION", // iTerm2
    "COLORFGBG",           // rxvt, Konsole, iTerm2: the parent's colours
    "TERMINFO",            // kitty, ghostty: their own terminfo directory
    "VTE_VERSION",         // GNOME Terminal, Tilix, Terminator, …
    "GNOME_TERMINAL_SCREEN",
    "GNOME_TERMINAL_SERVICE",
    "XTERM_VERSION",
    "XTERM_SHELL",
    "XTERM_LOCALE",
    "KITTY_WINDOW_ID",
    "KITTY_PID",
    "KITTY_PUBLIC_KEY",
    "KITTY_LISTEN_ON",
    "KITTY_INSTALLATION_DIR",
    "KITTY_SHELL_INTEGRATION",
    "WT_SESSION", // Windows Terminal (WSL)
    "WT_PROFILE_ID",
    "__CFBundleIdentifier", // macOS: bundle id of the app that started us
    // Terminal multiplexers: the child is not inside them.
    "TMUX",
    "TMUX_PANE",
    "STY", // GNU screen (its `WINDOW` goes too, see `build_env`)
    // State of the shell meltty was started from.
    "SHLVL",
    "OLDPWD",
    "COLUMNS", // would override the PTY size in many programs
    "LINES",
    // Startup notification tokens meant for meltty itself (Linux): a child
    // must not consume them.
    "DESKTOP_STARTUP_ID",
    "XDG_ACTIVATION_TOKEN",
    // meltty started again under XWayland (Linux, no graphics API on
    // Wayland): programs keep Wayland.
    "MELTTY_XWAYLAND",
];

/// Prefixes of inherited variables removed from the child's environment,
/// for terminals that set a whole family of variables.
pub const SCRUBBED_PREFIXES: &[&str] = &[
    "ITERM_",
    "ALACRITTY_",
    "WEZTERM_",
    "GHOSTTY_",
    "KONSOLE_",
    "TERMINATOR_",
    "TILIX_",
    "WARP_",
    "ZELLIJ",
];

fn is_scrubbed(name: &OsStr) -> bool {
    let name = name.as_bytes();
    SCRUBBED_VARS.iter().any(|v| v.as_bytes() == name)
        || SCRUBBED_PREFIXES
            .iter()
            .any(|p| name.starts_with(p.as_bytes()))
}

/// What the child's environment is built from, besides the inherited one.
pub(crate) struct EnvSpec<'a> {
    pub term: &'a str,
    pub term_program_version: &'a str,
    pub cwd: Option<&'a Path>,
    /// `(name, value)` set last, overriding everything else.
    pub extra: &'a [(OsString, OsString)],
    /// Removed after the defaults are applied (so they can remove defaults).
    pub remove: &'a [OsString],
    /// Set when none of `LC_ALL`, `LC_CTYPE` and `LANG` is set.
    pub locale_fallback: Option<(&'a str, &'a OsStr)>,
    /// Appended to `PATH` last.
    pub path_append: &'a [PathBuf],
}

/// The search path a child gets when there is no `PATH` to append to:
/// what launchd gives apps on macOS, and the usual one on Linux.
pub const DEFAULT_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Builds the child's environment from the `inherited` one:
///
/// 1. drop [`SCRUBBED_VARS`], [`SCRUBBED_PREFIXES`] (and screen's `WINDOW`
///    if `STY` is set);
/// 2. set `TERM`, `COLORTERM=truecolor`, `TERM_PROGRAM=meltty`,
///    `TERM_PROGRAM_VERSION` and `PWD` (the logical working directory, so
///    shells keep symlinked paths);
/// 3. apply the locale fallback if no locale variable is set;
/// 4. remove `spec.remove`, then set `spec.extra`;
/// 5. append `spec.path_append` to `PATH` (see [`append_path`]).
///
/// The result is sorted by name.
pub(crate) fn build_env(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    spec: &EnvSpec<'_>,
) -> Vec<(OsString, OsString)> {
    let mut env: BTreeMap<OsString, OsString> = inherited.into_iter().collect();
    let in_screen = env.contains_key(OsStr::new("STY"));
    env.retain(|name, _| !(is_scrubbed(name) || (in_screen && name == "WINDOW")));

    env.insert("TERM".into(), spec.term.into());
    env.insert("COLORTERM".into(), "truecolor".into());
    env.insert("TERM_PROGRAM".into(), "meltty".into());
    env.insert(
        "TERM_PROGRAM_VERSION".into(),
        spec.term_program_version.into(),
    );
    match spec.cwd {
        Some(cwd) => env.insert("PWD".into(), cwd.into()),
        None => env.remove(OsStr::new("PWD")),
    };

    if let Some((name, value)) = spec.locale_fallback {
        let has_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .any(|var| env.get(OsStr::new(var)).is_some_and(|v| !v.is_empty()));
        if !has_locale {
            env.insert(name.into(), value.into());
        }
    }

    for name in spec.remove {
        env.remove(name);
    }
    for (name, value) in spec.extra {
        env.insert(name.clone(), value.clone());
    }
    if !spec.path_append.is_empty() {
        let path = env.get(OsStr::new("PATH")).map(OsString::as_os_str);
        let path = append_path(path, spec.path_append);
        env.insert("PATH".into(), path);
    }
    env.into_iter().collect()
}

/// `path` with `dirs` added at the end, so programs earlier in the
/// search path win over them. Directories already in it, empty ones and
/// ones with a `:` (which would split them) are left out. Without a
/// `path`, [`DEFAULT_PATH`] comes first.
pub(crate) fn append_path(path: Option<&OsStr>, dirs: &[PathBuf]) -> OsString {
    let mut out = OsString::from(path.unwrap_or(OsStr::new(DEFAULT_PATH)));
    for dir in dirs {
        let dir = dir.as_os_str().as_bytes();
        if dir.is_empty() || dir.contains(&b':') {
            continue;
        }
        if out
            .as_bytes()
            .split(|&b| b == b':')
            .any(|entry| entry == dir)
        {
            continue;
        }
        if !out.is_empty() {
            out.push(":");
        }
        out.push(OsStr::from_bytes(dir));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> EnvSpec<'static> {
        EnvSpec {
            term: "xterm-256color",
            term_program_version: "1.2.3",
            cwd: Some(Path::new("/work/dir")),
            extra: &[],
            remove: &[],
            locale_fallback: None,
            path_append: &[],
        }
    }

    fn env(vars: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        vars.iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    fn get<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a str> {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.to_str().unwrap())
    }

    #[test]
    fn sets_terminal_identity() {
        let out = build_env(env(&[("PATH", "/bin"), ("TERM", "dumb")]), &spec());
        assert_eq!(get(&out, "TERM"), Some("xterm-256color"));
        assert_eq!(get(&out, "COLORTERM"), Some("truecolor"));
        assert_eq!(get(&out, "TERM_PROGRAM"), Some("meltty"));
        assert_eq!(get(&out, "TERM_PROGRAM_VERSION"), Some("1.2.3"));
        assert_eq!(get(&out, "PWD"), Some("/work/dir"));
        assert_eq!(get(&out, "PATH"), Some("/bin"));
    }

    #[test]
    fn removes_parent_terminal_variables() {
        let out = build_env(
            env(&[
                ("HOME", "/home/u"),
                ("TERM_SESSION_ID", "w0t0p0:ABC"),
                ("ITERM_SESSION_ID", "w0t0p0:ABC"),
                ("ITERM_PROFILE", "Default"),
                ("LC_TERMINAL", "iTerm2"),
                ("KITTY_WINDOW_ID", "1"),
                ("KITTY_PID", "123"),
                ("ALACRITTY_WINDOW_ID", "9"),
                ("ALACRITTY_SOCKET", "/tmp/s"),
                ("WEZTERM_PANE", "0"),
                ("VTE_VERSION", "7600"),
                ("TMUX", "/tmp/tmux-501/default,1,0"),
                ("TMUX_PANE", "%1"),
                ("SHLVL", "3"),
                ("OLDPWD", "/old"),
                ("COLUMNS", "80"),
                ("LINES", "24"),
                ("TERM_PROGRAM", "iTerm.app"),
                ("TERM_PROGRAM_VERSION", "3.5"),
            ]),
            &spec(),
        );
        let names: Vec<_> = out.iter().map(|(k, _)| k.to_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "COLORTERM",
                "HOME",
                "PWD",
                "TERM",
                "TERM_PROGRAM",
                "TERM_PROGRAM_VERSION"
            ]
        );
        assert_eq!(get(&out, "TERM_PROGRAM"), Some("meltty"));
    }

    #[test]
    fn screen_window_only_removed_inside_screen() {
        let out = build_env(env(&[("WINDOW", "2")]), &spec());
        assert_eq!(get(&out, "WINDOW"), Some("2"));
        let out = build_env(env(&[("WINDOW", "2"), ("STY", "1.pts")]), &spec());
        assert_eq!(get(&out, "WINDOW"), None);
        assert_eq!(get(&out, "STY"), None);
    }

    #[test]
    fn similar_names_are_kept() {
        let out = build_env(
            env(&[("TMUX_TMPDIR", "/t"), ("MY_TMUX", "x"), ("KITTY", "cat")]),
            &spec(),
        );
        assert_eq!(get(&out, "TMUX_TMPDIR"), Some("/t"));
        assert_eq!(get(&out, "MY_TMUX"), Some("x"));
        assert_eq!(get(&out, "KITTY"), Some("cat"));
    }

    #[test]
    fn no_cwd_removes_inherited_pwd() {
        let spec = EnvSpec {
            cwd: None,
            ..spec()
        };
        let out = build_env(env(&[("PWD", "/parent")]), &spec);
        assert_eq!(get(&out, "PWD"), None);
    }

    #[test]
    fn extras_override_and_removals_apply_to_defaults() {
        let extra = env(&[("TERM", "xterm-meltty"), ("FOO", "bar")]);
        let remove = vec![OsString::from("COLORTERM"), OsString::from("EDITOR")];
        let spec = EnvSpec {
            extra: &extra,
            remove: &remove,
            ..spec()
        };
        let out = build_env(env(&[("EDITOR", "vi")]), &spec);
        assert_eq!(get(&out, "TERM"), Some("xterm-meltty"));
        assert_eq!(get(&out, "FOO"), Some("bar"));
        assert_eq!(get(&out, "COLORTERM"), None);
        assert_eq!(get(&out, "EDITOR"), None);
    }

    #[test]
    fn locale_fallback_only_without_locale() {
        let spec = EnvSpec {
            locale_fallback: Some(("LANG", OsStr::new("pl_PL.UTF-8"))),
            ..spec()
        };
        let out = build_env(env(&[]), &spec);
        assert_eq!(get(&out, "LANG"), Some("pl_PL.UTF-8"));
        let out = build_env(env(&[("LANG", "")]), &spec);
        assert_eq!(get(&out, "LANG"), Some("pl_PL.UTF-8"));
        let out = build_env(env(&[("LC_CTYPE", "UTF-8")]), &spec);
        assert_eq!(get(&out, "LANG"), None);
        let out = build_env(env(&[("LC_ALL", "C")]), &spec);
        assert_eq!(get(&out, "LANG"), None);
    }

    #[test]
    fn path_append_goes_last() {
        let dirs = [PathBuf::from("/opt/meltty/bin")];
        let spec = EnvSpec {
            path_append: &dirs,
            ..spec()
        };
        let out = build_env(env(&[("PATH", "/usr/local/bin:/usr/bin")]), &spec);
        assert_eq!(
            get(&out, "PATH"),
            Some("/usr/local/bin:/usr/bin:/opt/meltty/bin")
        );
    }

    #[test]
    fn path_append_after_the_configured_path() {
        let dirs = [PathBuf::from("/m/bin")];
        let extra = env(&[("PATH", "/mine")]);
        let spec = EnvSpec {
            extra: &extra,
            path_append: &dirs,
            ..spec()
        };
        let out = build_env(env(&[("PATH", "/inherited")]), &spec);
        assert_eq!(get(&out, "PATH"), Some("/mine:/m/bin"));
    }

    #[test]
    fn path_append_without_path_starts_from_the_default() {
        let dirs = [PathBuf::from("/m/bin")];
        let appending = EnvSpec {
            path_append: &dirs,
            ..spec()
        };
        let out = build_env(env(&[]), &appending);
        let expected = format!("{DEFAULT_PATH}:/m/bin");
        assert_eq!(get(&out, "PATH"), Some(expected.as_str()));
        // Nothing to append: no PATH is made up.
        let out = build_env(env(&[]), &spec());
        assert_eq!(get(&out, "PATH"), None);
    }

    #[test]
    fn path_append_skips_present_and_unusable_directories() {
        let path = |p: &str, dirs: &[&str]| {
            let dirs: Vec<PathBuf> = dirs.iter().map(PathBuf::from).collect();
            append_path(Some(OsStr::new(p)), &dirs)
        };
        assert_eq!(path("/a:/b", &["/b"]), "/a:/b");
        assert_eq!(path("/a:/b", &["/a", "/c", "/c"]), "/a:/b:/c");
        assert_eq!(path("/a", &["", "/x:/y"]), "/a");
        assert_eq!(path("", &["/c"]), "/c");
        // A prefix of an entry is not the entry.
        assert_eq!(path("/a/bin", &["/a"]), "/a/bin:/a");
    }
}
