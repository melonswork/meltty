//! Automatic shell integration (`terminal.shell_integration`).
//!
//! The scripts in `shell-integration/` are built into the binary, written
//! to the cache directory once per run, and loaded by changing how the
//! shell starts, never by touching the user's startup files:
//!
//! - **zsh**: `ZDOTDIR` points at meltty's `.zshenv`, which puts the
//!   user's `ZDOTDIR` back (from `MELTTY_ZSH_ZDOTDIR`), sources the user's
//!   `.zshenv` and loads the integration;
//! - **bash**: `--posix` with `ENV` pointing at meltty's script, which
//!   leaves POSIX mode and reads the startup files bash would have read
//!   (`MELTTY_BASH_INJECT` says whether it is a login shell);
//! - **fish**: meltty's directory first in `XDG_DATA_DIRS`, so fish loads
//!   its `vendor_conf.d` script, which takes the directory out again;
//! - **sh** (and dash): `ENV` pointing at meltty's script, which an
//!   interactive sh reads after the profile files; it puts the user's
//!   `ENV` back (from `MELTTY_SH_ENV`) and reads it.
//!
//! Startup files may set `PATH` outright (Debian's `/etc/profile` does in
//! login shells), dropping what meltty appended to it
//! (`SpawnOptions::path_append`, where its `icat` and `imgcat` are), so
//! every script appends those directories again once the startup files
//! ran (`MELTTY_PATH_APPEND`); that is all the sh script does.
//!
//! Programs run with `-e`, or a `shell` with `shell_args`, are left alone.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use meltty_pty::{Program, SpawnOptions};

use crate::platform;

/// The scripts, by path below the installation directory.
const SCRIPTS: &[(&str, &str)] = &[
    (
        "zsh/.zshenv",
        include_str!("../../../shell-integration/zsh/.zshenv"),
    ),
    (
        "zsh/meltty-integration.zsh",
        include_str!("../../../shell-integration/zsh/meltty-integration.zsh"),
    ),
    (
        "bash/meltty.bash",
        include_str!("../../../shell-integration/bash/meltty.bash"),
    ),
    (
        FISH_SCRIPT,
        include_str!("../../../shell-integration/fish/vendor_conf.d/meltty-shell-integration.fish"),
    ),
    (
        "sh/meltty.sh",
        include_str!("../../../shell-integration/sh/meltty.sh"),
    ),
];

const FISH_SCRIPT: &str = "fish/vendor_conf.d/meltty-shell-integration.fish";

/// The directory the scripts are installed in, written on first use:
/// `<cache>/shell-integration/<hash of the scripts>`, so shells of an
/// older meltty that is still running keep their own copy. Later calls
/// check that the scripts are still there (cache cleaners may remove
/// them while meltty runs) and write them again if not. `None` (logged)
/// if they cannot be written: a shell pointed at missing scripts would
/// skip the user's startup files.
pub fn installed() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    let dir = DIR
        .get_or_init(|| {
            let Some(cache) = platform::cache_dir() else {
                log::warn!("shell integration: no cache directory");
                return None;
            };
            let dir = cache
                .join("shell-integration")
                .join(format!("{:016x}", scripts_hash()));
            match install(&dir) {
                Ok(()) => Some(dir),
                Err(err) => {
                    log::warn!("shell integration: cannot write {}: {err}", dir.display());
                    None
                }
            }
        })
        .as_deref()?;
    ensure_installed(dir).then_some(dir)
}

/// Make sure every script is below `dir`, writing them again if one is
/// missing. Returns whether they are all there.
fn ensure_installed(dir: &Path) -> bool {
    if SCRIPTS.iter().all(|(name, _)| dir.join(name).is_file()) {
        return true;
    }
    log::info!("shell integration: scripts missing, writing them again");
    match install(dir) {
        Ok(()) => true,
        Err(err) => {
            log::warn!("shell integration: cannot write {}: {err}", dir.display());
            false
        }
    }
}

/// FNV-1a over the scripts' names and contents.
fn scripts_hash() -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for (name, content) in SCRIPTS {
        for byte in name.bytes().chain([0]).chain(content.bytes()) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// Write the scripts below `dir`, each atomically (a temporary file
/// renamed into place) and only if it differs.
pub fn install(dir: &Path) -> io::Result<()> {
    for (name, content) in SCRIPTS {
        let path = dir.join(name);
        if fs::read(&path).is_ok_and(|old| old == content.as_bytes()) {
            continue;
        }
        let (Some(parent), Some(file)) = (path.parent(), path.file_name()) else {
            continue; // Invariant: every name has a directory and a file.
        };
        fs::create_dir_all(parent)?;
        let mut tmp = OsString::from(".");
        tmp.push(file);
        tmp.push(format!(".{}.tmp", std::process::id()));
        let tmp = parent.join(tmp);
        fs::write(&tmp, content)?;
        fs::rename(&tmp, &path)?;
    }
    Ok(())
}

/// The shells meltty has an integration for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    Zsh,
    Bash,
    Fish,
    /// A POSIX sh (dash, or bash as `sh`): only `PATH` is looked after.
    Sh,
}

impl Shell {
    /// The shell a path runs, by file name (`/bin/zsh`, `-bash`).
    fn of(path: &Path) -> Option<Shell> {
        let name = path.file_name()?.to_str()?.trim_start_matches('-');
        match name {
            "zsh" => Some(Shell::Zsh),
            "bash" => Some(Shell::Bash),
            "fish" => Some(Shell::Fish),
            "sh" | "dash" => Some(Shell::Sh),
            _ => None,
        }
    }
}

/// `options.path_append` as the scripts take it (`MELTTY_PATH_APPEND`):
/// joined with `:`, leaving out what `PATH` cannot hold (as meltty-pty
/// does); `None` if nothing is left.
fn path_append(options: &SpawnOptions) -> Option<OsString> {
    let mut joined = OsString::new();
    for dir in &options.path_append {
        let bytes = dir.as_os_str().as_encoded_bytes();
        if bytes.is_empty() || bytes.contains(&b':') {
            continue;
        }
        if !joined.is_empty() {
            joined.push(":");
        }
        joined.push(dir);
    }
    (!joined.is_empty()).then_some(joined)
}

/// Change `options` to load the integration installed in `dir`, if they
/// run zsh, bash, fish or sh as the shell (sh only when there are
/// directories to append to `PATH`). `inherited` looks up meltty's own
/// environment (the shell inherits it, under `options.env`). Returns
/// whether anything changed.
pub fn inject(
    options: &mut SpawnOptions,
    dir: &Path,
    inherited: impl Fn(&str) -> Option<OsString>,
) -> bool {
    inject_unless(options, dir, inherited, platform::OLD_BASH)
}

/// [`inject`], leaving bash alone when it resolves to one of `old_bash`.
fn inject_unless(
    options: &mut SpawnOptions,
    dir: &Path,
    inherited: impl Fn(&str) -> Option<OsString>,
    old_bash: &[&str],
) -> bool {
    let shell = match &options.program {
        Program::DefaultShell => meltty_pty::default_shell(),
        Program::Shell(path) => path.clone(),
        Program::Command { .. } => return false,
    };
    let Some(kind) = Shell::of(&shell) else {
        return false;
    };
    let path_append = path_append(options);
    if kind == Shell::Sh && path_append.is_none() {
        return false;
    }
    // What the shell will see: `terminal.env` over meltty's environment.
    let var = |name: &str| {
        options
            .env
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .or_else(|| inherited(name))
    };
    match kind {
        Shell::Zsh => {
            let user_zdotdir = var("ZDOTDIR");
            set(options, "ZDOTDIR", dir.join("zsh").into_os_string());
            set_or_remove(options, "MELTTY_ZSH_ZDOTDIR", user_zdotdir);
        }
        Shell::Bash => {
            let path = resolve(&shell, var("PATH").as_deref());
            let path = fs::canonicalize(&path).unwrap_or(path);
            // Both sides resolved: `/bin` is a link to `/usr/bin` on most
            // Linux systems.
            let is_old = |old: &&str| {
                let old = Path::new(old);
                path == old || fs::canonicalize(old).is_ok_and(|old| path == old)
            };
            if old_bash.iter().any(is_old) {
                log::info!(
                    "shell integration: {} is too old, not loaded",
                    path.display()
                );
                return false;
            }
            let user_env = var("ENV");
            let mode = if options.login_shell { "1 login" } else { "1" };
            set(
                options,
                "ENV",
                dir.join("bash/meltty.bash").into_os_string(),
            );
            set(options, "MELTTY_BASH_INJECT", mode.into());
            set_or_remove(options, "MELTTY_BASH_ENV", user_env);
            options.shell_args.insert(0, "--posix".into());
        }
        Shell::Fish => {
            let user_dirs = var("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
            let mut dirs = dir.as_os_str().to_owned();
            dirs.push(":");
            // The specification's default when it is unset.
            dirs.push(
                user_dirs
                    .as_deref()
                    .unwrap_or(OsStr::new("/usr/local/share:/usr/share")),
            );
            set(options, "XDG_DATA_DIRS", dirs);
            set(
                options,
                "MELTTY_SHELL_INTEGRATION_XDG_DIR",
                dir.as_os_str().to_owned(),
            );
        }
        Shell::Sh => {
            let user_env = var("ENV");
            set(options, "ENV", dir.join("sh/meltty.sh").into_os_string());
            set_or_remove(options, "MELTTY_SH_ENV", user_env);
        }
    }
    set_or_remove(options, "MELTTY_PATH_APPEND", path_append);
    true
}

/// Set `name` for the shell, replacing a value from `terminal.env`.
fn set(options: &mut SpawnOptions, name: &str, value: OsString) {
    options.env.retain(|(key, _)| key != name);
    options.env_remove.retain(|key| key != name);
    options.env.push((name.into(), value));
}

/// Set `name`, or make sure the shell does not inherit it.
fn set_or_remove(options: &mut SpawnOptions, name: &str, value: Option<OsString>) {
    match value {
        Some(value) => set(options, name, value),
        None => {
            options.env.retain(|(key, _)| key != name);
            options.env_remove.push(name.into());
        }
    }
}

/// The file a shell path runs: as given if it contains `/`, else the
/// first executable file of that name in `path` (`PATH`).
fn resolve(shell: &Path, path: Option<&OsStr>) -> PathBuf {
    if shell.components().count() > 1 || shell.is_absolute() {
        return shell.to_owned();
    }
    path.into_iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join(shell))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| shell.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn shell(path: &str) -> SpawnOptions {
        SpawnOptions {
            program: Program::Shell(path.into()),
            ..SpawnOptions::default()
        }
    }

    fn get<'a>(options: &'a SpawnOptions, name: &str) -> Option<&'a OsStr> {
        let values: Vec<_> = options.env.iter().filter(|(k, _)| k == name).collect();
        assert!(values.len() <= 1, "{name} set twice: {values:?}");
        values.first().map(|(_, v)| v.as_os_str())
    }

    fn removes(options: &SpawnOptions, name: &str) -> bool {
        options.env_remove.iter().any(|k| k == name)
    }

    fn nothing(_: &str) -> Option<OsString> {
        None
    }

    #[test]
    fn shells_are_recognised_by_file_name() {
        assert_eq!(Shell::of(Path::new("/bin/zsh")), Some(Shell::Zsh));
        assert_eq!(Shell::of(Path::new("-bash")), Some(Shell::Bash));
        assert_eq!(
            Shell::of(Path::new("/opt/homebrew/bin/fish")),
            Some(Shell::Fish)
        );
        assert_eq!(Shell::of(Path::new("/bin/sh")), Some(Shell::Sh));
        assert_eq!(Shell::of(Path::new("-dash")), Some(Shell::Sh));
        assert_eq!(Shell::of(Path::new("/bin/ksh")), None);
        assert_eq!(Shell::of(Path::new("/usr/bin/zsh-5.9")), None);
    }

    #[test]
    fn zsh_gets_meltty_zdotdir_and_keeps_the_users() {
        let dir = Path::new("/cache/si");
        let mut options = shell("/bin/zsh");
        assert!(inject_unless(&mut options, dir, nothing, &[]));
        assert_eq!(get(&options, "ZDOTDIR"), Some(OsStr::new("/cache/si/zsh")));
        assert!(removes(&options, "MELTTY_ZSH_ZDOTDIR"), "none to restore");

        let inherited = |name: &str| (name == "ZDOTDIR").then(|| "/home/u/.zsh".into());
        let mut options = shell("/bin/zsh");
        inject_unless(&mut options, dir, inherited, &[]);
        assert_eq!(
            get(&options, "MELTTY_ZSH_ZDOTDIR"),
            Some(OsStr::new("/home/u/.zsh"))
        );

        // `terminal.env` wins over the inherited value.
        let mut options = shell("/bin/zsh");
        options.env.push(("ZDOTDIR".into(), "/from/config".into()));
        inject_unless(&mut options, dir, inherited, &[]);
        assert_eq!(get(&options, "ZDOTDIR"), Some(OsStr::new("/cache/si/zsh")));
        assert_eq!(
            get(&options, "MELTTY_ZSH_ZDOTDIR"),
            Some(OsStr::new("/from/config"))
        );
    }

    #[test]
    fn bash_starts_in_posix_mode_with_env() {
        let dir = Path::new("/cache/si");
        let mut options = shell("/usr/local/bin/bash");
        assert!(inject_unless(&mut options, dir, nothing, &[]));
        assert_eq!(options.shell_args, ["--posix"]);
        assert_eq!(
            get(&options, "ENV"),
            Some(OsStr::new("/cache/si/bash/meltty.bash"))
        );
        assert_eq!(
            get(&options, "MELTTY_BASH_INJECT"),
            Some(OsStr::new("1 login"))
        );
        assert!(removes(&options, "MELTTY_BASH_ENV"));

        let inherited = |name: &str| (name == "ENV").then(|| "/home/u/.shrc".into());
        let mut options = SpawnOptions {
            login_shell: false,
            ..shell("bash")
        };
        inject_unless(&mut options, dir, inherited, &[]);
        assert_eq!(get(&options, "MELTTY_BASH_INJECT"), Some(OsStr::new("1")));
        assert_eq!(
            get(&options, "MELTTY_BASH_ENV"),
            Some(OsStr::new("/home/u/.shrc"))
        );
    }

    #[test]
    fn old_bash_is_left_alone() {
        let mut options = shell("/bin/bash");
        assert!(!inject_unless(
            &mut options,
            Path::new("/si"),
            nothing,
            &["/bin/bash"]
        ));
        assert!(options.env.is_empty() && options.shell_args.is_empty());
        // Found through PATH as well.
        let path = |name: &str| (name == "PATH").then(|| "/nonexistent:/bin".into());
        let mut options = shell("bash");
        if Path::new("/bin/bash").is_file() {
            assert!(!inject_unless(
                &mut options,
                Path::new("/si"),
                path,
                &["/bin/bash"]
            ));
        }
    }

    /// The listed path and the shell's may both go through links, as
    /// `/bin/bash` does where `/bin` links to `/usr/bin`.
    #[cfg(unix)]
    #[test]
    fn old_bash_is_found_through_links() {
        let dir = std::env::temp_dir().join(format!("meltty-old-bash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("usr/bin")).unwrap();
        std::os::unix::fs::symlink("usr/bin", dir.join("bin")).unwrap();
        fs::write(dir.join("usr/bin/bash"), "").unwrap();
        let listed = dir.join("bin/bash");
        let listed = listed.to_str().unwrap();
        for shell_path in [dir.join("bin/bash"), dir.join("usr/bin/bash")] {
            let mut options = shell(shell_path.to_str().unwrap());
            assert!(
                !inject_unless(&mut options, Path::new("/si"), nothing, &[listed]),
                "{}",
                shell_path.display()
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fish_finds_the_script_through_xdg_data_dirs() {
        let dir = Path::new("/cache/si");
        let mut options = shell("/usr/bin/fish");
        assert!(inject_unless(&mut options, dir, nothing, &[]));
        assert_eq!(
            get(&options, "XDG_DATA_DIRS"),
            Some(OsStr::new("/cache/si:/usr/local/share:/usr/share"))
        );
        assert_eq!(
            get(&options, "MELTTY_SHELL_INTEGRATION_XDG_DIR"),
            Some(OsStr::new("/cache/si"))
        );
        let inherited = |name: &str| (name == "XDG_DATA_DIRS").then(|| "/nix/share".into());
        let mut options = shell("/usr/bin/fish");
        inject_unless(&mut options, dir, inherited, &[]);
        assert_eq!(
            get(&options, "XDG_DATA_DIRS"),
            Some(OsStr::new("/cache/si:/nix/share"))
        );
        assert!(
            Path::new("/cache/si")
                .join(FISH_SCRIPT)
                .starts_with("/cache/si/fish")
        );
    }

    #[test]
    fn commands_and_other_shells_are_left_alone() {
        let mut options = SpawnOptions {
            program: Program::Command {
                program: "zsh".into(),
                args: vec!["-c".into(), "true".into()],
            },
            ..SpawnOptions::default()
        };
        assert!(!inject_unless(&mut options, Path::new("/si"), nothing, &[]));
        let mut options = shell("/bin/ksh");
        assert!(!inject_unless(&mut options, Path::new("/si"), nothing, &[]));
        assert!(options.env.is_empty() && options.env_remove.is_empty());
        // sh, with nothing to append to PATH, has nothing to do.
        let mut options = shell("/bin/sh");
        assert!(!inject_unless(&mut options, Path::new("/si"), nothing, &[]));
        assert!(options.env.is_empty() && options.env_remove.is_empty());
    }

    #[test]
    fn every_shell_is_told_what_to_append_to_path() {
        let dir = Path::new("/cache/si");
        for program in [
            "/bin/zsh",
            "/usr/local/bin/bash",
            "/usr/bin/fish",
            "/bin/sh",
        ] {
            let mut options = SpawnOptions {
                path_append: vec!["/app/bin".into()],
                ..shell(program)
            };
            assert!(inject_unless(&mut options, dir, nothing, &[]), "{program}");
            assert_eq!(
                get(&options, "MELTTY_PATH_APPEND"),
                Some(OsStr::new("/app/bin")),
                "{program}"
            );
        }
        // Left out as meltty-pty leaves them out of PATH.
        let mut options = SpawnOptions {
            path_append: vec!["/a".into(), "".into(), "/b:c".into(), "/d".into()],
            ..shell("/bin/zsh")
        };
        inject_unless(&mut options, dir, nothing, &[]);
        assert_eq!(
            get(&options, "MELTTY_PATH_APPEND"),
            Some(OsStr::new("/a:/d"))
        );
        // None: not inherited from a meltty meltty was started from.
        let mut options = shell("/bin/zsh");
        inject_unless(&mut options, dir, nothing, &[]);
        assert!(removes(&options, "MELTTY_PATH_APPEND"));
    }

    #[test]
    fn sh_reads_meltty_env_and_then_the_users() {
        let dir = Path::new("/cache/si");
        let inherited = |name: &str| (name == "ENV").then(|| "/home/u/.shrc".into());
        let mut options = SpawnOptions {
            path_append: vec!["/app/bin".into()],
            ..shell("/bin/sh")
        };
        assert!(inject_unless(&mut options, dir, inherited, &[]));
        assert_eq!(
            get(&options, "ENV"),
            Some(OsStr::new("/cache/si/sh/meltty.sh"))
        );
        assert_eq!(
            get(&options, "MELTTY_SH_ENV"),
            Some(OsStr::new("/home/u/.shrc"))
        );
        assert!(options.shell_args.is_empty());
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "meltty-shell-integration-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn install_writes_every_script_once() {
        let dir = temp_dir("install");
        install(&dir).unwrap();
        for (name, content) in SCRIPTS {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), *content);
        }
        let zshenv = dir.join("zsh/.zshenv");
        let before = fs::metadata(&zshenv).unwrap().modified().unwrap();
        install(&dir).unwrap();
        assert_eq!(fs::metadata(&zshenv).unwrap().modified().unwrap(), before);
        fs::write(&zshenv, "stale").unwrap();
        install(&dir).unwrap();
        assert_eq!(fs::read_to_string(&zshenv).unwrap(), SCRIPTS[0].1);
        let leftovers = fs::read_dir(dir.join("zsh"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_scripts_are_written_again() {
        let dir = temp_dir("ensure");
        assert!(ensure_installed(&dir), "writes them the first time");
        fs::remove_file(dir.join(FISH_SCRIPT)).unwrap();
        assert!(ensure_installed(&dir));
        assert_eq!(
            fs::read_to_string(dir.join(FISH_SCRIPT)).unwrap(),
            SCRIPTS[3].1
        );
        // A cache cleaner removed the whole directory.
        fs::remove_dir_all(&dir).unwrap();
        assert!(ensure_installed(&dir));
        for (name, content) in SCRIPTS {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), *content);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unwritable_scripts_are_not_used() {
        let dir = temp_dir("unwritable");
        // A file where the directory should be.
        fs::write(&dir, "").unwrap();
        assert!(!ensure_installed(&dir.join("si")));
        fs::remove_file(&dir).unwrap();
    }

    /// The first of `candidates` that exists.
    fn find(candidates: &[&str]) -> Option<PathBuf> {
        candidates.iter().map(PathBuf::from).find(|p| p.is_file())
    }

    /// `options` with `bin` appended to `PATH` as meltty-pty appends it:
    /// the shell starts with `/usr/bin:/bin:BIN`.
    fn with_bin(mut options: SpawnOptions, bin: &Path) -> SpawnOptions {
        options.path_append = vec![bin.to_owned()];
        let mut path = OsString::from("/usr/bin:/bin:");
        path.push(bin);
        options.env.push(("PATH".into(), path));
        options
    }

    /// Run `options`' shell interactively with `script` (`-i -c`), in a
    /// clean environment with `home` as `HOME`; returns stdout.
    fn run(options: &SpawnOptions, home: &Path, script: &str) -> String {
        let Program::Shell(shell) = &options.program else {
            unreachable!("tests run shells")
        };
        let mut command = Command::new(shell);
        command
            .args(&options.shell_args)
            .args(["-i", "-c", script])
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .env("TERM", "dumb")
            .envs(options.env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::null());
        let out = command.output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn zsh_loads_the_integration_and_the_users_files() {
        let Some(zsh) = find(&["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh"]) else {
            return; // No zsh here.
        };
        let dir = temp_dir("zsh");
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join(".zshenv"), "export FROM_ZSHENV=1\n").unwrap();
        fs::write(home.join(".zshrc"), "FROM_ZSHRC=1\n").unwrap();
        install(&dir.join("si")).unwrap();
        let mut options = shell(zsh.to_str().unwrap());
        inject_unless(&mut options, &dir.join("si"), nothing, &[]);
        let out = run(
            &options,
            &home,
            r#"print -r -- "$FROM_ZSHENV $FROM_ZSHRC ${ZDOTDIR-unset} $precmd_functions $preexec_functions""#,
        );
        assert_eq!(
            out.trim(),
            "1 1 unset _meltty_precmd_status _meltty_first_prompt _meltty_preexec"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn zsh_puts_meltty_path_back_after_the_startup_files() {
        let Some(zsh) = find(&["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh"]) else {
            return; // No zsh here.
        };
        let dir = temp_dir("zsh-path");
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        install(&dir.join("si")).unwrap();
        let script =
            r#"_meltty_first_prompt >/dev/null; print -r -- "$PATH ${+MELTTY_PATH_APPEND}""#;
        for (zshrc, expected) in [
            // Set outright: the directory goes back at the end.
            ("path=(/usr/bin /bin)\n", "/usr/bin:/bin:/app/bin 0"),
            // Kept (or moved): it stays where it is, once.
            ("path=(/app/bin /usr/bin)\n", "/app/bin:/usr/bin 0"),
            ("", "/usr/bin:/bin:/app/bin 0"),
        ] {
            fs::write(home.join(".zshrc"), zshrc).unwrap();
            let mut options = with_bin(shell(zsh.to_str().unwrap()), Path::new("/app/bin"));
            inject_unless(&mut options, &dir.join("si"), nothing, &[]);
            assert_eq!(run(&options, &home, script).trim(), expected, "{zshrc:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn zsh_ctrl_u_deletes_to_the_start_of_the_line() {
        let Some(zsh) = find(&["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh"]) else {
            return; // No zsh here.
        };
        let dir = temp_dir("zsh-keys");
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        install(&dir.join("si")).unwrap();
        let mut options = shell(zsh.to_str().unwrap());
        inject_unless(&mut options, &dir.join("si"), nothing, &[]);
        let script = "_meltty_first_prompt >/dev/null; bindkey -M emacs '^U'";
        let out = run(&options, &home, script);
        assert_eq!(out.trim(), r#""^U" backward-kill-line"#);
        // A binding of the user's own stays.
        fs::write(home.join(".zshrc"), "bindkey -M emacs '^U' undo\n").unwrap();
        let out = run(&options, &home, script);
        assert_eq!(out.trim(), r#""^U" undo"#);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bash_loads_the_integration_and_the_users_files() {
        let Some(bash) = find(&[
            "/opt/homebrew/bin/bash",
            "/usr/local/bin/bash",
            "/usr/bin/bash",
        ]) else {
            return; // No bash 4+ at a known place.
        };
        let dir = temp_dir("bash");
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join(".bashrc"), "FROM_BASHRC=1\n").unwrap();
        fs::write(home.join(".bash_profile"), "FROM_PROFILE=1\n").unwrap();
        install(&dir.join("si")).unwrap();
        let script = r#"echo "${FROM_BASHRC-} ${FROM_PROFILE-} ${ENV-unset} $(set -o | grep -c 'posix.*on') ${PROMPT_COMMAND[*]}""#;
        for (login, expected) in [
            (false, "1  unset 0 _meltty_prompt_status; _meltty_prompt"),
            (true, " 1 unset 0 _meltty_prompt_status; _meltty_prompt"),
        ] {
            let mut options = SpawnOptions {
                login_shell: login,
                ..shell(bash.to_str().unwrap())
            };
            inject_unless(&mut options, &dir.join("si"), nothing, &[]);
            let out = run(&options, &home, script);
            assert_eq!(out.trim_end_matches('\n'), expected, "login {login}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bash_puts_meltty_path_back_after_the_startup_files() {
        let Some(bash) = find(&[
            "/opt/homebrew/bin/bash",
            "/usr/local/bin/bash",
            "/usr/bin/bash",
        ]) else {
            return; // No bash 4+ at a known place.
        };
        let dir = temp_dir("bash-path");
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        // As Debian's /etc/profile does for a login shell.
        fs::write(home.join(".bash_profile"), "PATH=/usr/bin:/bin\n").unwrap();
        fs::write(home.join(".bashrc"), "").unwrap();
        install(&dir.join("si")).unwrap();
        let script = r#"echo "$PATH ${MELTTY_PATH_APPEND-unset}""#;
        for login in [true, false] {
            let options = SpawnOptions {
                login_shell: login,
                ..shell(bash.to_str().unwrap())
            };
            let mut options = with_bin(options, Path::new("/app/bin"));
            inject_unless(&mut options, &dir.join("si"), nothing, &[]);
            let out = run(&options, &home, script);
            assert_eq!(out.trim(), "/usr/bin:/bin:/app/bin unset", "login {login}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sh_puts_meltty_path_back_after_the_profile() {
        let Some(sh) = find(&["/bin/sh"]) else {
            return;
        };
        let dir = temp_dir("sh-path");
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join(".profile"), "PATH=/usr/bin:/bin; export PATH\n").unwrap();
        fs::write(home.join(".shrc"), "FROM_SHRC=1\n").unwrap();
        install(&dir.join("si")).unwrap();
        let script = r#"echo "$PATH ${ENV-unset} ${MELTTY_PATH_APPEND-unset} ${FROM_SHRC-0}""#;
        let shrc = home.join(".shrc");
        let shrc = shrc.to_str().unwrap();
        for (user_env, expected) in [
            (None, "/usr/bin:/bin:/app/bin unset unset 0".to_owned()),
            (Some(shrc), format!("/usr/bin:/bin:/app/bin {shrc} unset 1")),
        ] {
            let inherited = |name: &str| user_env.filter(|_| name == "ENV").map(OsString::from);
            let mut options = with_bin(shell(sh.to_str().unwrap()), Path::new("/app/bin"));
            inject_unless(&mut options, &dir.join("si"), inherited, &[]);
            // A login shell, which reads ~/.profile.
            options.shell_args.push("-l".into());
            let out = run(&options, &home, script);
            assert_eq!(out.trim(), expected, "ENV {user_env:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fish_puts_meltty_path_back_after_config_fish() {
        let Some(fish) = find(&[
            "/usr/bin/fish",
            "/opt/homebrew/bin/fish",
            "/usr/local/bin/fish",
        ]) else {
            return; // No fish here.
        };
        let dir = temp_dir("fish-path");
        let home = dir.join("home");
        fs::create_dir_all(home.join(".config/fish")).unwrap();
        fs::write(
            home.join(".config/fish/config.fish"),
            "set -gx PATH /usr/bin /bin\n",
        )
        .unwrap();
        install(&dir.join("si")).unwrap();
        let mut options = with_bin(shell(fish.to_str().unwrap()), Path::new("/app/bin"));
        inject_unless(&mut options, &dir.join("si"), nothing, &[]);
        // fish greets, and fish 4 reports the directory at the prompt: the
        // last line is the script's.
        let script = "emit fish_prompt; echo; echo (string join : $PATH) (set -q MELTTY_PATH_APPEND; and echo set; or echo unset)";
        let out = run(&options, &home, script);
        assert_eq!(
            out.lines().last(),
            Some("/usr/bin:/bin:/app/bin unset"),
            "{out:?}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
