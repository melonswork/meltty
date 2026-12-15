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
    }

    #[test]
    fn invalid_pids_are_rejected() {
        assert_eq!(to_pid_t(0), None);
        assert_eq!(to_pid_t(u32::MAX), None);
        assert_eq!(to_pid_t(1), Some(1));
        assert_eq!(process_name(0), None);
    }
}
