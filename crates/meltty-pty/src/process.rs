//! Information about running processes, used for "new split in the same
//! directory", tab titles and "a process is still running, close?" prompts.
//!
//! All lookups are best effort: they return `None` when the process is gone,
//! belongs to another user, or the platform offers no way to ask.

use std::path::PathBuf;

use crate::sys;

/// Converts a public `u32` pid to `pid_t`, rejecting 0 and values that do
/// not fit (they would address process groups or be invalid).
pub(crate) fn to_pid_t(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok().filter(|&pid| pid > 0)
}

/// The current working directory of process `pid`.
///
/// macOS: `proc_pidinfo(PROC_PIDVNODEPATHINFO)`; Linux: `/proc/<pid>/cwd`.
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    sys::process_cwd(to_pid_t(pid)?)
}

/// The short name of process `pid`'s executable, such as `zsh`, `vim` or
/// `ssh` (without a login shell's leading `-`).
///
/// macOS: `proc_name`, falling back to the file name of `proc_pidpath`;
/// Linux: `/proc/<pid>/comm` (truncated to 15 bytes by the kernel).
pub fn process_name(pid: u32) -> Option<String> {
    sys::process_name(to_pid_t(pid)?)
}

/// Most bytes of a process's arguments looked at.
pub const MAX_ARGS_BYTES: usize = 64 * 1024;

/// Most arguments returned.
pub const MAX_ARGS: usize = 256;

/// The arguments process `pid` runs with, `argv[0]` first, as it shows
/// them now (programs may rewrite them, as `sshd` and `postgres` do):
/// the first [`MAX_ARGS`] of them in the first [`MAX_ARGS_BYTES`] bytes,
/// invalid UTF-8 replaced. `None` when the process is gone, belongs to
/// another user (on macOS) or shows none.
///
/// macOS: `sysctl(KERN_PROCARGS2)`; Linux: `/proc/<pid>/cmdline`.
pub fn process_args(pid: u32) -> Option<Vec<String>> {
    let args = sys::process_args(to_pid_t(pid)?)?;
    (!args.is_empty()).then_some(args)
}

/// The NUL-terminated strings at the start of `bytes`, at most `count`
/// (and [`MAX_ARGS`]) of them; a last one without its NUL counts too.
pub(crate) fn split_args(bytes: &[u8], count: usize) -> Vec<String> {
    let bytes = &bytes[..bytes.len().min(MAX_ARGS_BYTES)];
    let bytes = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes
        .split(|&b| b == 0)
        .take(count.min(MAX_ARGS))
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

/// The arguments in a `KERN_PROCARGS2` buffer: `argc` (a native `i32`),
/// the executable's path, NUL padding, then `argc` NUL-terminated
/// arguments (and the environment, which is never looked at). Kept apart
/// from the `sysctl` so that it is tested on every platform.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_procargs2(buf: &[u8]) -> Option<Vec<String>> {
    let argc: [u8; 4] = buf.get(..4)?.try_into().ok()?;
    let argc = usize::try_from(i32::from_ne_bytes(argc)).ok()?;
    let rest = &buf[4..];
    // The executable's path, then the padding.
    let path_end = rest.iter().position(|&b| b == 0)?;
    let rest = &rest[path_end..];
    let start = rest.iter().position(|&b| b != 0)?;
    Some(split_args(&rest[start..], argc))
}

/// This machine's host name, to tell whether a directory a shell reports
/// (OSC 7 `file://host/path`) is local.
pub fn host_name() -> Option<String> {
    sys::host_name()
}

/// The parent process id of process `pid`.
pub fn parent_pid(pid: u32) -> Option<u32> {
    let ppid = sys::parent_pid(to_pid_t(pid)?)?;
    u32::try_from(ppid).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn own_cwd() {
        let cwd = process_cwd(std::process::id()).expect("own cwd");
        let expected = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(cwd.canonicalize().unwrap(), expected);
    }

    #[test]
    fn child_name_cwd_and_parent() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let mut child = Command::new("sleep")
            .arg("10")
            .current_dir(&dir)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        // `sleep` may take a moment to exec; poll until the name settles.
        let mut name = None;
        for _ in 0..200 {
            name = process_name(pid);
            if name.as_deref() == Some("sleep") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(name.as_deref(), Some("sleep"));
        assert_eq!(process_cwd(pid).unwrap().canonicalize().unwrap(), dir);
        assert_eq!(parent_pid(pid), Some(std::process::id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn child_args() {
        let mut child = Command::new("sleep")
            .arg("37")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        // Before `exec` the child shows the test's arguments.
        let mut args = None;
        for _ in 0..200 {
            args = process_args(pid);
            if args
                .as_ref()
                .is_some_and(|a| a.last().map(String::as_str) == Some("37"))
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let args = args.expect("args");
        assert_eq!(args.len(), 2, "{args:?}");
        assert!(args[0].ends_with("sleep"), "{args:?}");
        assert_eq!(args[1], "37");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn long_and_many_args_are_cut() {
        let long = "x".repeat(100_000);
        let many: Vec<String> = (0..1000).map(|i| i.to_string()).collect();
        for args in [vec![long.clone()], many] {
            // A shell that keeps running (`:` after `sleep` keeps it from
            // replacing itself with `sleep`), the arguments its `$1`….
            let mut child = Command::new("sh")
                .args(["-c", "sleep 30; :", "sh"])
                .args(&args)
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            let pid = child.id();
            let mut got = None;
            for _ in 0..200 {
                got = process_args(pid).filter(|a| a.get(1).map(String::as_str) == Some("-c"));
                if got.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            child.kill().ok();
            child.wait().unwrap();
            let got = got.expect("the arguments");
            let bytes: usize = got.iter().map(|a| a.len() + 1).sum();
            // A NUL after each but the cut one.
            assert!(bytes <= MAX_ARGS_BYTES + 1, "{bytes}");
            assert_eq!(got[2], "sleep 30; :");
            if args.len() == 1 {
                // Cut at the byte limit.
                assert_eq!(got.len(), 5);
                assert!(got[4].len() < 100_000 && got[4].len() > 60_000);
            } else {
                assert_eq!(got.len(), MAX_ARGS);
                assert_eq!(got[255], "251");
            }
        }
    }

    #[test]
    fn args_split_at_nuls() {
        assert_eq!(
            split_args(b"vim\0src/main.rs\0", 10),
            ["vim", "src/main.rs"]
        );
        assert_eq!(split_args(b"ssh\0prod", 10), ["ssh", "prod"]);
        assert_eq!(split_args(b"a\0b\0c\0", 2), ["a", "b"]);
        assert_eq!(split_args(b"a\0\0c\0", 10), ["a", "", "c"]);
        assert!(split_args(b"", 10).is_empty());
        assert!(split_args(b"\0", 10).is_empty());
        assert_eq!(split_args(b"caf\xc3\0", 10), ["caf\u{fffd}"]);
        let many = b"x\0".repeat(1000);
        assert_eq!(split_args(&many, usize::MAX).len(), MAX_ARGS);
    }

    #[test]
    fn procargs2_buffers_are_parsed() {
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend_from_slice(b"/usr/bin/vim\0\0\0\0vim\0notes.md\0HOME=/x\0");
        assert_eq!(parse_procargs2(&buf).unwrap(), ["vim", "notes.md"]);
        // Cut short: what is there.
        assert_eq!(
            parse_procargs2(&buf[..buf.len() - 14]).unwrap(),
            ["vim", "not"]
        );
        // Bogus.
        assert_eq!(parse_procargs2(b"\x01\0"), None);
        assert_eq!(parse_procargs2(&(-1i32).to_ne_bytes()), None);
        let mut no_args = 0i32.to_ne_bytes().to_vec();
        no_args.extend_from_slice(b"/bin/x\0\0HOME=/\0");
        assert_eq!(parse_procargs2(&no_args).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn own_host_name() {
        let name = host_name().expect("host name");
        assert!(!name.is_empty() && !name.contains('\0'));
    }

    #[test]
    fn missing_process() {
        // Pids are capped well below i32::MAX on both platforms.
        let pid = i32::MAX as u32 - 1;
        assert_eq!(process_cwd(pid), None);
        assert_eq!(process_name(pid), None);
        assert_eq!(parent_pid(pid), None);
        assert_eq!(process_args(pid), None);
    }

    #[test]
    fn invalid_pids_are_rejected() {
        assert_eq!(to_pid_t(0), None);
        assert_eq!(to_pid_t(u32::MAX), None);
        assert_eq!(to_pid_t(1), Some(1));
        assert_eq!(process_name(0), None);
    }
}
