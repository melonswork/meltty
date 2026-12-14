//! How a child process ended.

use std::fmt;

/// How the child process of a PTY ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExitStatus {
    /// The process exited normally with this code (`exit(code)`).
    Exited(i32),
    /// The process was terminated by a signal.
    Signaled {
        /// The signal number (`SIGHUP`, `SIGKILL`, …).
        signal: i32,
        /// Whether a core dump was written.
        core_dumped: bool,
    },
    /// The status could not be collected, for example because something
    /// else in the process reaped the child (a `SIGCHLD` handler calling
    /// `waitpid(-1, …)`, or `SIGCHLD` set to `SIG_IGN`).
    Unknown,
}

impl ExitStatus {
    /// Decodes a raw status as returned by `waitpid(2)` (the same encoding
    /// as `std::os::unix::process::ExitStatusExt::from_raw`).
    pub fn from_raw(status: libc::c_int) -> Self {
        if libc::WIFEXITED(status) {
            Self::Exited(libc::WEXITSTATUS(status))
        } else if libc::WIFSIGNALED(status) {
            Self::Signaled {
                signal: libc::WTERMSIG(status),
                core_dumped: libc::WCOREDUMP(status),
            }
        } else {
            Self::Unknown
        }
    }

    /// Whether the process exited with code 0.
    pub fn success(self) -> bool {
        self == Self::Exited(0)
    }

    /// The exit code, if the process exited normally.
    pub fn code(self) -> Option<i32> {
        match self {
            Self::Exited(code) => Some(code),
            _ => None,
        }
    }

    /// The terminating signal, if the process was killed by one.
    pub fn signal(self) -> Option<i32> {
        match self {
            Self::Signaled { signal, .. } => Some(signal),
            _ => None,
        }
    }
}

impl fmt::Display for ExitStatus {
    /// Short human readable text such as `exited with code 1` or
    /// `killed by SIGKILL`, for "process exited" banners.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Exited(code) => write!(f, "exited with code {code}"),
            Self::Signaled {
                signal,
                core_dumped,
            } => {
                match signal_name(signal) {
                    Some(name) => write!(f, "killed by {name}")?,
                    None => write!(f, "killed by signal {signal}")?,
                }
                if core_dumped {
                    f.write_str(" (core dumped)")?;
                }
                Ok(())
            }
            Self::Unknown => f.write_str("exited"),
        }
    }
}

/// The name of a common signal (`SIGTERM`), or `None` for unusual ones.
/// Signal numbers differ between platforms, hence the lookup through libc.
fn signal_name(signal: i32) -> Option<&'static str> {
    Some(match signal {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        libc::SIGXCPU => "SIGXCPU",
        libc::SIGXFSZ => "SIGXFSZ",
        libc::SIGSYS => "SIGSYS",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_normal_exit() {
        // Exit code lives in bits 8..16 of the wait status on Linux and macOS.
        let status = ExitStatus::from_raw(3 << 8);
        assert_eq!(status, ExitStatus::Exited(3));
        assert_eq!(status.code(), Some(3));
        assert!(!status.success());
        assert!(ExitStatus::from_raw(0).success());
    }

    #[test]
    fn decodes_signal() {
        let status = ExitStatus::from_raw(libc::SIGKILL);
        assert_eq!(
            status,
            ExitStatus::Signaled {
                signal: libc::SIGKILL,
                core_dumped: false
            }
        );
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert_eq!(status.code(), None);
    }

    #[test]
    fn decodes_core_dump() {
        let status = ExitStatus::from_raw(libc::SIGSEGV | 0x80);
        assert_eq!(
            status,
            ExitStatus::Signaled {
                signal: libc::SIGSEGV,
                core_dumped: true
            }
        );
    }

    #[test]
    fn display() {
        assert_eq!(ExitStatus::Exited(1).to_string(), "exited with code 1");
        assert_eq!(
            ExitStatus::Signaled {
                signal: libc::SIGHUP,
                core_dumped: false
            }
            .to_string(),
            "killed by SIGHUP"
        );
        assert_eq!(
            ExitStatus::Signaled {
                signal: libc::SIGSEGV,
                core_dumped: true
            }
            .to_string(),
            "killed by SIGSEGV (core dumped)"
        );
        assert_eq!(
            ExitStatus::Signaled {
                signal: 1000,
                core_dumped: false
            }
            .to_string(),
            "killed by signal 1000"
        );
        assert_eq!(ExitStatus::Unknown.to_string(), "exited");
    }
}
