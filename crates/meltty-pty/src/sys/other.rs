//! Other Unix systems: process information is not available.

use std::ffi::{OsString, c_int};
use std::path::{Path, PathBuf};

use crate::options::CommandLine;

/// Login shells need no wrapper here: the shell runs with argv[0] `-<name>`.
pub(crate) fn login_shell_command(_shell: &Path, _shell_args: &[OsString]) -> Option<CommandLine> {
    None
}

pub(crate) fn locale_fallback() -> Option<(&'static str, OsString)> {
    None
}

pub(crate) fn process_cwd(_pid: libc::pid_t) -> Option<PathBuf> {
    None
}

pub(crate) fn process_name(_pid: libc::pid_t) -> Option<String> {
    None
}

pub(crate) fn process_args(_pid: libc::pid_t) -> Option<Vec<String>> {
    None
}

pub(crate) fn parent_pid(_pid: libc::pid_t) -> Option<libc::pid_t> {
    None
}

pub(crate) fn first_child(_pid: libc::pid_t) -> Option<libc::pid_t> {
    None
}

/// Marks every inherited descriptor above 2 close-on-exec in the forked
/// child, by sweeping the whole descriptor range.
pub(crate) struct FdSweep {
    limit: c_int,
}

impl FdSweep {
    /// Prepares a sweep.
    pub(crate) fn new() -> Self {
        Self {
            limit: super::sweep_limit(),
        }
    }

    /// Runs in the child. Async-signal-safe.
    pub(crate) fn run(&mut self) {
        super::cloexec_range(self.limit);
    }
}
